use crate::{admission::Admission, connections::PeerConnection, protocol::ScrollMessage};
use alloy_primitives::bytes::BytesMut;
use futures::{Stream, StreamExt};
use reth_eth_wire::multiplex::ProtocolConnection;
use reth_network::Direction;
use std::{
    pin::Pin,
    task::{Context, Poll, ready},
};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_stream::wrappers::UnboundedReceiverStream;
use tracing::trace;

mod handler;
pub(crate) use handler::ScrollConnectionHandler;

#[derive(Debug)]
pub struct ScrollWireConnection<St = ProtocolConnection> {
    conn: St,
    pub direction: Direction,
    outbound: UnboundedReceiverStream<ScrollMessage>,
    admission: Admission,
    peer: PeerConnection,
}

impl<St> ScrollWireConnection<St> {
    pub(crate) fn new(
        conn: St,
        direction: Direction,
        outbound: UnboundedReceiver<ScrollMessage>,
        admission: Admission,
        peer: PeerConnection,
    ) -> Self {
        Self {
            conn,
            direction,
            outbound: outbound.into(),
            admission,
            peer,
        }
    }
}

impl<St: Stream<Item = BytesMut> + Unpin> Stream for ScrollWireConnection<St> {
    type Item = BytesMut;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        // Invalid or overflowing traffic must also yield, rather than monopolize the network task.
        for _ in 0..16 {
            if let Poll::Ready(Some(message)) = this.outbound.poll_next_unpin(cx) {
                return Poll::Ready(Some(message.encoded()));
            }

            let Some(message) = ready!(this.conn.poll_next_unpin(cx)) else {
                return Poll::Ready(None);
            };
            if let Err(error) = this.admission.receive(&this.peer, &message) {
                trace!(target: "dogeos::scroll_wire", peer_id = %this.peer.peer_id, %error, "rejected block announcement; closing scroll-wire connection");
                return Poll::Ready(None);
            }
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        admission::{Limits, PeerBudget},
        connections::Connections,
    };

    #[test]
    fn overflowing_ready_input_yields_after_a_finite_poll_budget() {
        let (config, message) = crate::admission::tests::signed_message();
        let limits = Limits {
            count: 1,
            peer_count: 1,
            ..Limits::default()
        };
        let (admission, receiver) = Admission::channel(config, limits);
        let (outbound, outbound_rx) = tokio::sync::mpsc::unbounded_channel();
        let peer =
            Connections::default().register(reth_network_api::PeerId::random(), outbound, || {
                PeerBudget::new(limits)
            });
        let input = futures::stream::iter(std::iter::repeat_n(message, 33));
        let mut connection =
            ScrollWireConnection::new(input, Direction::Incoming, outbound_rx, admission, peer);
        let waker = futures::task::noop_waker();
        assert!(
            connection
                .poll_next_unpin(&mut Context::from_waker(&waker))
                .is_pending()
        );
        assert_eq!(connection.conn.size_hint(), (17, Some(17)));
        assert_eq!(receiver.len(), 1);
    }
}
