use crate::{
    ScrollWireConfig, ScrollWireEvents,
    admission::{Admission, Limits, PeerBudget},
    connection::ScrollConnectionHandler,
    connections::{Connections, PeerConnection},
};
use reth_network::protocol::ProtocolHandler;
use reth_network_api::PeerId;
use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub struct ScrollWireProtocolState {
    pub(crate) admission: Admission,
    connections: Connections,
}

impl ScrollWireProtocolState {
    pub(crate) fn register(
        &self,
        peer_id: PeerId,
        outbound: mpsc::UnboundedSender<super::ScrollMessage>,
    ) -> PeerConnection {
        self.connections
            .register(peer_id, outbound, || PeerBudget::new(self.admission.limits))
    }
}

#[derive(Debug)]
pub struct ScrollWireProtocolHandler {
    state: ScrollWireProtocolState,
    config: ScrollWireConfig,
}

impl ScrollWireProtocolHandler {
    pub fn new(config: ScrollWireConfig) -> (Self, ScrollWireEvents) {
        let (admission, blocks) = Admission::channel(config, Limits::default());
        let connections = Connections::default();
        (
            Self {
                state: ScrollWireProtocolState {
                    admission,
                    connections: connections.clone(),
                },
                config,
            },
            ScrollWireEvents {
                blocks,
                connections,
            },
        )
    }
}

impl ProtocolHandler for ScrollWireProtocolHandler {
    type ConnectionHandler = ScrollConnectionHandler;

    fn on_incoming(&self, _socket_addr: std::net::SocketAddr) -> Option<Self::ConnectionHandler> {
        Some(ScrollConnectionHandler::new(
            self.state.clone(),
            self.config,
        ))
    }

    fn on_outgoing(
        &self,
        _socket_addr: std::net::SocketAddr,
        _peer_id: PeerId,
    ) -> Option<Self::ConnectionHandler> {
        Some(ScrollConnectionHandler::new(
            self.state.clone(),
            self.config,
        ))
    }
}
