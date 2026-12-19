use alloy_primitives::Address;
use alloy_rpc_types_engine::PayloadStatus;
use dogeos_reth_consensus::DogeosConsensus;
use dogeos_reth_engine::DogeosEngineTypes;
use dogeos_scroll_wire::{
    BlockSignatureError, LRU_CACHE_SIZE, ScrollWireEvent, ScrollWireManager, verify_block_signature,
};
use futures::StreamExt;
use reth_consensus::{Consensus, ConsensusError};
use reth_engine_primitives::{BeaconOnNewPayloadError, ConsensusEngineHandle};
use reth_network::cache::LruCache;
use reth_payload_primitives::PayloadTypes;
use reth_primitives_traits::Block;

#[derive(Debug, thiserror::Error)]
pub enum ScrollWireImportError {
    #[error(transparent)]
    Signature(#[from] BlockSignatureError),
    #[error(transparent)]
    Body(#[from] ConsensusError),
    #[error(transparent)]
    Engine(#[from] BeaconOnNewPayloadError),
}

/// Converts verified `scroll/1` block announcements into Engine `new_payload` messages.
#[derive(Debug)]
pub struct DogeosScrollWireEngineImporter {
    manager: ScrollWireManager,
    engine: ConsensusEngineHandle<DogeosEngineTypes>,
    authorized_signer: Option<Address>,
    blocks_seen: LruCache<(alloy_primitives::B256, alloy_primitives::Signature)>,
}

impl DogeosScrollWireEngineImporter {
    pub fn new(
        manager: ScrollWireManager,
        engine: ConsensusEngineHandle<DogeosEngineTypes>,
        authorized_signer: Option<Address>,
    ) -> Self {
        Self {
            manager,
            engine,
            authorized_signer,
            blocks_seen: LruCache::new(LRU_CACHE_SIZE),
        }
    }

    pub async fn import_event(
        &mut self,
        event: ScrollWireEvent,
    ) -> Result<Option<PayloadStatus>, ScrollWireImportError> {
        let ScrollWireEvent {
            block, signature, ..
        } = event;
        // Intentionally redundant: public import_event callers can construct events directly,
        // while the network path has already authenticated the signer and transaction root.
        verify_block_signature(&block.header, &signature, self.authorized_signer)?;
        let block_key = (block.header.hash_slow(), signature);
        if self.blocks_seen.contains(&block_key) {
            return Ok(None);
        }
        let block = block.seal_slow();
        // A signed header only identifies its body after the body roots have been checked.
        DogeosConsensus.validate_body_against_header(block.body(), block.sealed_header())?;
        self.blocks_seen.insert(block_key);
        let payload = <DogeosEngineTypes as PayloadTypes>::block_to_payload(block, None);
        Ok(Some(self.engine.new_payload(payload).await?))
    }

    /// Runs until the channel closes or the task is cancelled, logging rejected announcements.
    pub async fn run(mut self) {
        while let Some(event) = self.manager.next().await {
            if let Err(error) = self.import_event(event).await {
                tracing::warn!(target: "dogeos::scroll_wire", %error, "failed to import announced block");
            }
        }
        tracing::debug!(target: "dogeos::scroll_wire", "block channel closed; importer stopped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_consensus::{SignableTransaction, TxLegacy};
    use alloy_primitives::{B256, Signature, U256};
    use dogeos_reth_primitives::DogeosBlock;
    use futures::FutureExt;
    use reth_engine_primitives::BeaconEngineMessage;
    use reth_network_api::PeerId;

    fn importer(
        authorized_signer: Option<Address>,
    ) -> (
        DogeosScrollWireEngineImporter,
        tokio::sync::mpsc::UnboundedReceiver<BeaconEngineMessage<DogeosEngineTypes>>,
    ) {
        let (_handler, events) = dogeos_scroll_wire::ScrollWireProtocolHandler::new(
            dogeos_scroll_wire::ScrollWireConfig::new(true),
        );
        let (engine_tx, engine_rx) = tokio::sync::mpsc::unbounded_channel();
        (
            DogeosScrollWireEngineImporter::new(
                ScrollWireManager::new(events),
                ConsensusEngineHandle::new(engine_tx),
                authorized_signer,
            ),
            engine_rx,
        )
    }

    #[test]
    fn verified_announcement_is_sent_to_engine_as_new_payload() {
        let (mut importer, mut engine_rx) = importer(None);
        let block = DogeosBlock::default();
        let expected_hash = block.header.hash_slow();
        let event = ScrollWireEvent::new(
            PeerId::random(),
            block,
            Signature::new(U256::from(1), U256::from(2), false),
        );

        let (result, ()) = futures::executor::block_on(async {
            futures::join!(importer.import_event(event), async {
                let BeaconEngineMessage::NewPayload { payload, tx, .. } =
                    engine_rx.recv().await.unwrap()
                else {
                    panic!("expected new-payload message")
                };
                assert_eq!(payload.block_hash(), expected_hash);
                drop(tx);
            })
        });
        assert!(matches!(result, Err(ScrollWireImportError::Engine(_))));
    }

    #[test]
    fn unauthorized_announcement_never_reaches_engine() {
        let (mut importer, mut engine_rx) = importer(Some(Address::repeat_byte(0x11)));
        let event = ScrollWireEvent::new(
            PeerId::random(),
            DogeosBlock::default(),
            Signature::new(U256::from(1), U256::from(2), false),
        );
        let result = futures::executor::block_on(importer.import_event(event));
        assert!(matches!(result, Err(ScrollWireImportError::Signature(_))));
        assert!(matches!(
            engine_rx.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
    }

    #[test]
    fn mismatched_transactions_do_not_suppress_matching_announcement() {
        let mut malformed = DogeosBlock::default();
        malformed.body.transactions.push(
            TxLegacy::default()
                .into_signed(Signature::new(U256::from(1), U256::from(2), false))
                .into(),
        );
        assert_mismatched_body_does_not_suppress_matching_announcement(malformed);
    }

    #[test]
    fn mismatched_ommers_do_not_suppress_matching_announcement() {
        let mut malformed = DogeosBlock::default();
        malformed.body.ommers.push(Default::default());
        assert_mismatched_body_does_not_suppress_matching_announcement(malformed);
    }

    #[test]
    fn unexpected_withdrawals_do_not_suppress_matching_announcement() {
        let mut malformed = DogeosBlock::default();
        malformed.body.withdrawals = Some(Default::default());
        assert_mismatched_body_does_not_suppress_matching_announcement(malformed);
    }

    fn assert_mismatched_body_does_not_suppress_matching_announcement(malformed: DogeosBlock) {
        use reth_primitives_traits::crypto::secp256k1::{recover_signer, sign_message};

        let peer_id = PeerId::random();
        let block = DogeosBlock::default();
        let digest = dogeos_scroll_wire::signature_hash(&block.header);
        let signature = sign_message(B256::repeat_byte(1), digest).unwrap();
        let signer = recover_signer(&signature, digest).unwrap();
        let (mut importer, mut engine_rx) = importer(Some(signer));
        assert_eq!(malformed.header, block.header);

        let result = importer
            .import_event(ScrollWireEvent::new(peer_id, malformed, signature))
            .now_or_never()
            .expect("a mismatched body must be rejected before awaiting the engine");
        assert!(matches!(result, Err(ScrollWireImportError::Body(_))));
        assert!(matches!(
            engine_rx.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));

        let (result, ()) = futures::executor::block_on(async {
            futures::join!(
                importer.import_event(ScrollWireEvent::new(peer_id, block, signature)),
                async {
                    let BeaconEngineMessage::NewPayload { tx, .. } =
                        engine_rx.recv().await.unwrap()
                    else {
                        panic!("expected new-payload message")
                    };
                    drop(tx);
                }
            )
        });
        assert!(matches!(result, Err(ScrollWireImportError::Engine(_))));
    }

    #[test]
    fn duplicate_announcement_is_not_sent_to_engine_twice() {
        let (mut importer, mut engine_rx) = importer(None);
        let peer_id = PeerId::random();
        let block = DogeosBlock::default();
        let signature = Signature::new(U256::from(1), U256::from(2), false);

        let first = ScrollWireEvent::new(peer_id, block.clone(), signature);
        let (result, ()) = futures::executor::block_on(async {
            futures::join!(importer.import_event(first), async {
                let BeaconEngineMessage::NewPayload { tx, .. } = engine_rx.recv().await.unwrap()
                else {
                    panic!("expected new-payload message")
                };
                drop(tx);
            })
        });
        assert!(matches!(result, Err(ScrollWireImportError::Engine(_))));

        let duplicate = ScrollWireEvent::new(peer_id, block, signature);
        assert_eq!(
            futures::executor::block_on(importer.import_event(duplicate)).unwrap(),
            None
        );
        assert!(matches!(
            engine_rx.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
    }
    #[test]
    fn importer_stops_when_block_channel_closes() {
        let (importer, _engine_rx) = importer(None);
        assert!(importer.run().now_or_never().is_some());
    }
}
