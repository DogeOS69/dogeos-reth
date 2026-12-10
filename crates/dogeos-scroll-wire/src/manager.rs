use crate::{
    AnnounceBlockError,
    admission::QueuedBlock,
    connections::Connections,
    protocol::{NewBlock, ScrollMessage, ScrollWireEvent},
};
use reth_network_api::PeerId;
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};
use tokio::sync::mpsc;

pub const LRU_CACHE_SIZE: u32 = 100;

/// Bounded block delivery and shared current connection state returned by the protocol handler.
#[derive(Debug)]
pub struct ScrollWireEvents {
    pub(crate) blocks: mpsc::Receiver<QueuedBlock>,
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

impl Future for ScrollWireManager {
    type Output = ScrollWireEvent;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match self.get_mut().events.blocks.poll_recv(cx) {
            Poll::Ready(Some(block)) => Poll::Ready(block.consume()),
            Poll::Ready(None) | Poll::Pending => Poll::Pending,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admission::{Limits, PeerBudget};
    use alloy_primitives::{Signature, U256};
    use dogeos_reth_primitives::DogeosBlock;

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
    fn registration_and_close_are_visible_without_consuming_blocks() {
        let mut manager = manager();
        let peer_id = PeerId::random();
        let (outbound, mut receiver) = mpsc::unbounded_channel();
        let peer = manager
            .events
            .connections
            .register(peer_id, outbound, || PeerBudget::new(Limits::default()));
        assert!(manager.is_connected(peer_id));
        assert_eq!(manager.connected_peers().collect::<Vec<_>>(), vec![peer_id]);
        let block = announcement();
        manager.announce_block(peer_id, &block).unwrap();
        assert!(matches!(receiver.try_recv().unwrap().payload,
            crate::protocol::ScrollMessagePayload::NewBlock(actual) if actual == block));
        drop(peer);
        assert!(!manager.is_connected(peer_id));
    }

    #[test]
    fn stale_close_preserves_replacement_connection() {
        let mut manager = manager();
        let peer_id = PeerId::random();
        let (old, _old_receiver) = mpsc::unbounded_channel();
        let old_peer = manager
            .events
            .connections
            .register(peer_id, old, || PeerBudget::new(Limits::default()));
        let (new, mut new_receiver) = mpsc::unbounded_channel();
        let new_peer = manager
            .events
            .connections
            .register(peer_id, new, || PeerBudget::new(Limits::default()));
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
        let _peer = manager
            .events
            .connections
            .register(peer_id, outbound, || PeerBudget::new(Limits::default()));
        drop(receiver);
        assert!(matches!(manager.announce_block(peer_id, &announcement()),
            Err(AnnounceBlockError::SendFailed(id)) if id == peer_id));
        assert!(!manager.is_connected(peer_id));
        assert!(matches!(manager.announce_block(peer_id, &announcement()),
            Err(AnnounceBlockError::PeerNotConnected(id)) if id == peer_id));
    }
}
