use crate::{
    AnnounceBlockError,
    connections::Connections,
    protocol::{NewBlock, ScrollMessage, ScrollWireEvent},
};
use futures::Stream;
use reth_network_api::PeerId;
use std::{
    pin::Pin,
    task::{Context, Poll},
};
use tokio::sync::mpsc;

pub const LRU_CACHE_SIZE: u32 = 100;

/// Bounded block delivery and shared current connection state returned by the protocol handler.
#[derive(Debug)]
pub struct ScrollWireEvents {
    pub(crate) blocks: mpsc::Receiver<ScrollWireEvent>,
    pub(crate) connections: Connections,
}

#[derive(Debug)]
pub struct ScrollWireManager {
    pub(crate) events: ScrollWireEvents,
}

impl ScrollWireManager {
    pub const fn new(events: ScrollWireEvents) -> Self {
        Self { events }
    }

    pub fn announce_block(
        &mut self,
        peer_id: PeerId,
        block: &NewBlock,
    ) -> Result<(), AnnounceBlockError> {
        self.events
            .connections
            .send(peer_id, ScrollMessage::new_block(block.clone()))
    }

    /// Snapshot current peers; connection registration/closure never waits for block consumption.
    pub fn connected_peers(&self) -> impl Iterator<Item = PeerId> {
        self.events.connections.peers()
    }

    pub fn is_connected(&self, peer_id: PeerId) -> bool {
        self.events.connections.contains(peer_id)
    }
}

impl Stream for ScrollWireManager {
    type Item = ScrollWireEvent;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.get_mut().events.blocks.poll_recv(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_primitives::{Signature, U256};
    use dogeos_reth_primitives::DogeosBlock;
    use futures::{FutureExt, StreamExt};

    fn manager() -> ScrollWireManager {
        let (_, blocks) = mpsc::channel(1);
        ScrollWireManager::new(ScrollWireEvents {
            blocks,
            connections: Connections::default(),
        })
    }

    fn announcement() -> NewBlock {
        NewBlock::new(
            Signature::new(U256::from(3), U256::from(4), true),
            DogeosBlock::default(),
        )
    }

    #[test]
    fn registration_and_close_work_while_the_block_queue_is_full() {
        let (config, encoded) = crate::admission::tests::signed_message();
        let (mut admission, mut manager) = crate::admission::tests::setup(config, 1);
        crate::admission::tests::send(&mut admission, encoded, PeerId::random());
        let peer_id = PeerId::random();
        let (outbound, mut receiver) = mpsc::unbounded_channel();
        let peer = manager.events.connections.register(peer_id, outbound);
        assert!(manager.is_connected(peer_id));
        assert_eq!(manager.connected_peers().collect::<Vec<_>>(), vec![peer_id]);
        let block = announcement();
        manager.announce_block(peer_id, &block).unwrap();
        assert!(matches!(receiver.try_recv().unwrap().payload,
            crate::protocol::ScrollMessagePayload::NewBlock(actual) if actual == block));
        drop(peer);
        assert!(!manager.is_connected(peer_id));
        assert_eq!(manager.events.blocks.len(), 1);
        for _ in 0..64 {
            let (outbound, _receiver) = mpsc::unbounded_channel();
            let peer = manager
                .events
                .connections
                .register(PeerId::random(), outbound);
            assert_eq!(manager.connected_peers().count(), 1);
            drop(peer);
            assert_eq!(manager.connected_peers().count(), 0);
        }
        assert_eq!(manager.events.blocks.len(), 1);
    }

    #[test]
    fn stale_close_preserves_replacement_connection() {
        let mut manager = manager();
        let peer_id = PeerId::random();
        let (old, _old_receiver) = mpsc::unbounded_channel();
        let old_peer = manager.events.connections.register(peer_id, old);
        let (new, mut new_receiver) = mpsc::unbounded_channel();
        let new_peer = manager.events.connections.register(peer_id, new);
        drop(old_peer);
        assert!(manager.is_connected(peer_id));
        manager.announce_block(peer_id, &announcement()).unwrap();
        assert!(new_receiver.try_recv().is_ok());
        drop(new_peer);
        assert!(!manager.is_connected(peer_id));
    }

    #[test]
    fn failed_send_removes_the_connection() {
        let mut manager = manager();
        let peer_id = PeerId::random();
        let (outbound, receiver) = mpsc::unbounded_channel();
        let _peer = manager.events.connections.register(peer_id, outbound);
        drop(receiver);
        assert!(matches!(manager.announce_block(peer_id, &announcement()),
            Err(AnnounceBlockError::SendFailed(id)) if id == peer_id));
        assert!(!manager.is_connected(peer_id));
        assert!(matches!(manager.announce_block(peer_id, &announcement()),
            Err(AnnounceBlockError::PeerNotConnected(id)) if id == peer_id));
    }
    #[test]
    fn closed_block_channel_terminates_the_stream() {
        assert!(matches!(manager().next().now_or_never(), Some(None)));
    }
}
