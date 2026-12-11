use crate::{
    admission::{Admission, AuthenticatedBlock},
    connections::PeerConnection,
    protocol::ScrollMessage,
};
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
use tracing::debug;

mod handler;
pub(crate) use handler::ScrollConnectionHandler;

#[derive(Debug)]
pub struct ScrollWireConnection<St = ProtocolConnection> {
    conn: St,
    pub direction: Direction,
    outbound: UnboundedReceiverStream<ScrollMessage>,
    admission: Admission,
    peer: PeerConnection,
    pending: Option<AuthenticatedBlock>,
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
            pending: None,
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

            if let Err(error) = ready!(this.admission.poll_send(
                &mut this.pending,
                this.peer.peer_id,
                cx,
            )) {
                debug!(target: "dogeos::scroll_wire", peer_id = %this.peer.peer_id, %error,
                    "block delivery stopped; closing scroll-wire connection");
                return Poll::Ready(None);
            }
            let Some(message) = ready!(this.conn.poll_next_unpin(cx)) else {
                return Poll::Ready(None);
            };
            match this.admission.authenticate(message) {
                Ok(block) => this.pending = Some(block),
                Err(error) => {
                    debug!(target: "dogeos::scroll_wire", peer_id = %this.peer.peer_id, %error,
                        "rejected block announcement; closing scroll-wire connection");
                    return Poll::Ready(None);
                }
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
        admission::tests::{encode, send, setup, signed_message, supported_block},
        connections::Connections,
    };
    use futures::{FutureExt, stream};
    use reth_network_api::PeerId;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use std::task::{Wake, Waker};

    #[derive(Default)]
    struct WakeCount(AtomicUsize);
    impl Wake for WakeCount {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn full_queue_retains_the_block_registers_a_waker_and_stops_reading_until_capacity_returns() {
        let (config, first) = signed_message();
        let mut block = supported_block();
        block.header.number = 1;
        let (_, second) = encode(block);
        let (mut admission, mut manager) = setup(config, 1);
        send(&mut admission, first.clone(), PeerId::random());
        let frames = Arc::new(AtomicUsize::new(0));
        let frames_seen = frames.clone();
        let input = stream::iter([first, second])
            .inspect(move |_| {
                frames_seen.fetch_add(1, Ordering::Relaxed);
            })
            .chain(stream::pending());
        let (outbound, outbound_rx) = tokio::sync::mpsc::unbounded_channel();
        let peer_id = PeerId::random();
        let peer = manager.events.connections.register(peer_id, outbound);
        let mut connection =
            ScrollWireConnection::new(input, Direction::Incoming, outbound_rx, admission, peer);
        let wake_count = Arc::new(WakeCount::default());
        let waker = Waker::from(wake_count.clone());
        let mut cx = Context::from_waker(&waker);
        for _ in 0..3 {
            assert!(connection.poll_next_unpin(&mut cx).is_pending());
        }
        assert_eq!(frames.load(Ordering::Relaxed), 1);
        assert!(connection.pending.is_some());
        assert_eq!(manager.events.blocks.len(), 1);
        manager.next().now_or_never().unwrap().unwrap();
        assert!(wake_count.0.load(Ordering::Relaxed) > 0);
        assert!(connection.poll_next_unpin(&mut cx).is_pending());
        assert_eq!(frames.load(Ordering::Relaxed), 2);
        assert_eq!(
            manager
                .next()
                .now_or_never()
                .unwrap()
                .unwrap()
                .block
                .header
                .number,
            0
        );
        assert!(connection.poll_next_unpin(&mut cx).is_pending());
        assert_eq!(
            manager
                .next()
                .now_or_never()
                .unwrap()
                .unwrap()
                .block
                .header
                .number,
            1
        );
        assert!(manager.is_connected(peer_id));
        drop(connection);
        assert!(!manager.is_connected(peer_id));
    }

    #[test]
    fn future_timestamp_does_not_drop_the_block_or_close_the_peer() {
        let mut block = supported_block();
        block.header.timestamp = u64::MAX;
        let (config, message) = encode(block);
        let (admission, mut manager) = setup(config, 1);
        let (outbound, outbound_rx) = tokio::sync::mpsc::unbounded_channel();
        let peer_id = PeerId::random();
        let peer = manager.events.connections.register(peer_id, outbound);
        let input = stream::iter([message]).chain(stream::pending());
        let mut connection =
            ScrollWireConnection::new(input, Direction::Incoming, outbound_rx, admission, peer);
        let waker = futures::task::noop_waker();
        assert!(
            connection
                .poll_next_unpin(&mut Context::from_waker(&waker))
                .is_pending()
        );
        assert_eq!(
            manager
                .next()
                .now_or_never()
                .unwrap()
                .unwrap()
                .block
                .header
                .timestamp,
            u64::MAX
        );
        assert!(manager.is_connected(peer_id));
    }

    #[test]
    fn ready_announcements_yield_after_a_finite_poll_budget() {
        let (config, message) = signed_message();
        let (admission, manager) = setup(config, 32);
        let (outbound, outbound_rx) = tokio::sync::mpsc::unbounded_channel();
        let peer = Connections::default().register(PeerId::random(), outbound);
        let input = stream::iter(std::iter::repeat_n(message, 33));
        let mut connection =
            ScrollWireConnection::new(input, Direction::Incoming, outbound_rx, admission, peer);
        let waker = futures::task::noop_waker();
        assert!(
            connection
                .poll_next_unpin(&mut Context::from_waker(&waker))
                .is_pending()
        );
        assert_eq!(connection.conn.size_hint(), (17, Some(17)));
        assert_eq!(manager.events.blocks.len(), 15);
        assert!(connection.pending.is_some());
    }
}
