use crate::protocol::ScrollMessage;
use reth_network_api::PeerId;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc::UnboundedSender;

/// Current connection state, updated synchronously even when block consumption is stalled.
/// Keeping current state avoids an unbounded history of connection/control events.
#[derive(Debug, Clone, Default)]
pub(crate) struct Connections(Arc<Mutex<Registry>>);

#[derive(Debug, Default)]
struct Registry {
    active: HashMap<PeerId, UnboundedSender<ScrollMessage>>,
}

impl Connections {
    pub(crate) fn register(
        &self,
        peer_id: PeerId,
        outbound: UnboundedSender<ScrollMessage>,
    ) -> PeerConnection {
        let mut registry = self.0.lock().expect("scroll-wire connections lock");
        registry.active.insert(peer_id, outbound.clone());
        PeerConnection {
            peer_id,
            outbound,
            connections: self.clone(),
        }
    }

    pub(crate) fn peers(&self) -> impl Iterator<Item = PeerId> {
        self.0
            .lock()
            .expect("scroll-wire connections lock")
            .active
            .keys()
            .copied()
            .collect::<Vec<_>>()
            .into_iter()
    }

    pub(crate) fn contains(&self, peer_id: PeerId) -> bool {
        self.0
            .lock()
            .expect("scroll-wire connections lock")
            .active
            .contains_key(&peer_id)
    }

    pub(crate) fn send(
        &self,
        peer_id: PeerId,
        message: ScrollMessage,
    ) -> Result<(), crate::AnnounceBlockError> {
        let mut registry = self.0.lock().expect("scroll-wire connections lock");
        let sender = registry
            .active
            .get(&peer_id)
            .ok_or(crate::AnnounceBlockError::PeerNotConnected(peer_id))?;
        if sender.send(message).is_err() {
            registry.active.remove(&peer_id);
            return Err(crate::AnnounceBlockError::SendFailed(peer_id));
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(crate) struct PeerConnection {
    pub(crate) peer_id: PeerId,
    outbound: UnboundedSender<ScrollMessage>,
    connections: Connections,
}

impl Drop for PeerConnection {
    fn drop(&mut self) {
        let mut registry = self
            .connections
            .0
            .lock()
            .expect("scroll-wire connections lock");
        // A late close from an old connection must not unregister its replacement.
        if registry
            .active
            .get(&self.peer_id)
            .is_some_and(|sender| sender.same_channel(&self.outbound))
        {
            registry.active.remove(&self.peer_id);
        }
    }
}
