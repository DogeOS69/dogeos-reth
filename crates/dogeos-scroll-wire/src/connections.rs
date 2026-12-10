use crate::{admission::PeerBudget, protocol::ScrollMessage};
use reth_network_api::PeerId;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::mpsc::UnboundedSender;

/// Current connection state, updated synchronously even when block consumption is stalled.
/// Keeping current state avoids an unbounded history of connection/control events.
#[derive(Debug, Clone, Default)]
pub(crate) struct Connections(Arc<Mutex<Registry>>);

#[derive(Debug, Default)]
struct Registry {
    active: HashMap<PeerId, UnboundedSender<ScrollMessage>>,
    budgets: HashMap<PeerId, Weak<PeerBudget>>,
}

impl Connections {
    pub(crate) fn register(
        &self,
        peer_id: PeerId,
        outbound: UnboundedSender<ScrollMessage>,
        new_budget: impl FnOnce() -> PeerBudget,
    ) -> PeerConnection {
        let mut registry = self.0.lock().expect("scroll-wire connections lock");
        registry
            .budgets
            .retain(|_, budget| budget.strong_count() != 0);
        let budget = registry
            .budgets
            .get(&peer_id)
            .and_then(Weak::upgrade)
            .unwrap_or_else(|| Arc::new(new_budget()));
        registry.budgets.insert(peer_id, Arc::downgrade(&budget));
        registry.active.insert(peer_id, outbound.clone());
        PeerConnection {
            peer_id,
            budget,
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
    pub(crate) budget: Arc<PeerBudget>,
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
        registry
            .budgets
            .retain(|peer, budget| *peer != self.peer_id || budget.strong_count() > 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admission::Limits;

    #[test]
    fn connection_churn_under_saturation_keeps_only_current_control_state_and_live_budgets() {
        let (config, message) = crate::admission::tests::signed_message();
        let limits = Limits {
            count: 1,
            ..Limits::default()
        };
        let (admission, receiver) = crate::admission::Admission::channel(config, limits);
        let connections = Connections::default();
        let (outbound, _receiver) = tokio::sync::mpsc::unbounded_channel();
        let first = connections.register(PeerId::random(), outbound, || PeerBudget::new(limits));
        admission.receive(&first, &message).unwrap();
        drop(first);
        for _ in 0..64 {
            let (outbound, _receiver) = tokio::sync::mpsc::unbounded_channel();
            let peer = connections.register(PeerId::random(), outbound, || {
                PeerBudget::new(Limits::default())
            });
            assert_eq!(connections.peers().count(), 1);
            drop(peer);
            let registry = connections.0.lock().unwrap();
            assert!(registry.active.is_empty());
            assert_eq!(registry.budgets.len(), 1); // Only the queued block retains a budget.
            assert_eq!(receiver.len(), 1);
        }
        drop(receiver);
        let (outbound, _receiver) = tokio::sync::mpsc::unbounded_channel();
        let last = connections.register(PeerId::random(), outbound, || PeerBudget::new(limits));
        drop(last);
        assert!(connections.0.lock().unwrap().budgets.is_empty());
    }
}
