use super::*;
use crate::{NewBlock, ScrollWireEvents, ScrollWireManager, connections::Connections};
use alloy_consensus::{
    SignableTransaction, TxEip1559, TxEip2930, TxEip7702, TxLegacy,
    proofs::calculate_transaction_root,
};
use alloy_eips::{eip2930::AccessListItem, eip7702::Authorization};
use alloy_primitives::{Address, Bytes, U256};
use alloy_rlp::Encodable;
use dogeos_reth_primitives::DogeosBlock;
use futures::{FutureExt, StreamExt};
use reth_primitives_traits::crypto::secp256k1::{recover_signer, sign_message};

pub(crate) fn supported_block() -> DogeosBlock {
    let mut block = DogeosBlock::default();
    block.header.difficulty = U256::ONE;
    block.header.base_fee_per_gas = Some(1);
    block.header.gas_limit = 30_000_000;
    block
}

pub(crate) fn encode(mut block: DogeosBlock) -> (ScrollWireConfig, BytesMut) {
    block.header.transactions_root = calculate_transaction_root(&block.body.transactions);
    let digest = crate::signature_hash(&block.header);
    let signature = sign_message(B256::repeat_byte(1), digest).unwrap();
    let signer = recover_signer(&signature, digest).unwrap();
    (
        ScrollWireConfig::new(true).with_authorized_signer(Some(signer)),
        ScrollMessage::new_block(NewBlock::new(signature, block)).encoded(),
    )
}

pub(crate) fn signed_message() -> (ScrollWireConfig, BytesMut) {
    encode(supported_block())
}

pub(crate) fn setup(config: ScrollWireConfig, capacity: usize) -> (Admission, ScrollWireManager) {
    let (admission, blocks) = Admission::channel(config, capacity);
    let manager = ScrollWireManager::new(ScrollWireEvents {
        blocks,
        connections: Connections::default(),
    });
    (admission, manager)
}

pub(crate) fn send(admission: &mut Admission, encoded: BytesMut, peer: PeerId) {
    let mut pending = Some(admission.authenticate(encoded).unwrap());
    let waker = futures::task::noop_waker();
    assert!(matches!(
        admission.poll_send(&mut pending, peer, &mut Context::from_waker(&waker)),
        Poll::Ready(Ok(()))
    ));
    assert!(pending.is_none());
}

#[test]
fn changed_body_cannot_poison_delivery_of_the_matching_signed_block() {
    let (config, good) = signed_message();
    let (mut admission, mut manager) = setup(config, 1);
    let mut message = ScrollMessage::decode(&mut &good[..]).unwrap();
    let ScrollMessagePayload::NewBlock(block) = &mut message.payload;
    block.block.body.transactions.push(
        dogeos_protocol_types::TxL1Message {
            input: Bytes::from(vec![7; 120 * 1024]),
            ..Default::default()
        }
        .into(),
    );
    assert!(matches!(
        admission.authenticate(message.encoded()),
        Err(AdmissionError::TransactionsRoot { .. })
    ));
    assert_eq!(manager.events.blocks.len(), 0);
    let peer = PeerId::random();
    send(&mut admission, good, peer);
    let event = manager.next().now_or_never().unwrap().unwrap();
    assert_eq!(event.peer_id, peer);
    assert!(event.block.body.transactions.is_empty());
}

#[test]
fn signed_frame_block_commits_to_both_calldata_and_proof_bytes() {
    use alloy_consensus::TxEip8141;
    use alloy_eips::{
        eip2718::Encodable2718,
        eip8141::{Frame, FrameMode, SECP256K1_VERIFIER},
    };

    let mut data = vec![32, 32];
    data.extend_from_slice(Address::repeat_byte(0xa0).into_word().as_slice());
    data.extend_from_slice(&[0; 32 + 65]);
    let mut tx = TxEip8141 {
        chain_id: 20,
        sender: Address::repeat_byte(0xa0),
        frames: vec![
            Frame {
                mode: FrameMode::Proof,
                target: SECP256K1_VERIFIER.into(),
                data: data.clone().into(),
                ..Default::default()
            },
            Frame {
                data: Bytes::from_static(b"call"),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let mut block = supported_block();
    block.body.transactions.push(tx.clone().into());
    assert_eq!(block.body.transactions[0].encoded_2718()[0], 0x06);
    let expected = block.body.clone();
    let (config, good) = encode(block);
    let (mut admission, mut manager) = setup(config, 1);

    let mut changed = ScrollMessage::decode(&mut &good[..]).unwrap();
    let ScrollMessagePayload::NewBlock(announcement) = &mut changed.payload;
    let mut changed_proof = tx.clone();
    *data.last_mut().unwrap() = 1;
    changed_proof.frames[0].data = data.into();
    assert_eq!(changed_proof.signature_hash(), tx.signature_hash());
    announcement.block.body.transactions[0] = changed_proof.into();
    assert!(matches!(
        admission.authenticate(changed.encoded()),
        Err(AdmissionError::TransactionsRoot { .. })
    ));

    let ScrollMessagePayload::NewBlock(announcement) = &mut changed.payload;
    tx.frames[1].data = Bytes::from_static(b"Call");
    announcement.block.body.transactions[0] = tx.into();
    assert!(matches!(
        admission.authenticate(changed.encoded()),
        Err(AdmissionError::TransactionsRoot { .. })
    ));

    send(&mut admission, good, PeerId::random());
    assert_eq!(
        manager.next().now_or_never().unwrap().unwrap().block.body,
        expected
    );
}

#[test]
fn unsigned_header_fields_and_bad_authority_are_rejected_before_capacity() {
    let (config, good) = signed_message();
    let (mut admission, manager) = setup(config, 1);
    send(&mut admission, good, PeerId::random());
    let variants: [fn(&mut Header); 6] = [
        |h| h.extra_data = Bytes::from_static(b"noncanonical"),
        |h| h.withdrawals_root = Some(B256::ZERO),
        |h| h.blob_gas_used = Some(0),
        |h| h.excess_blob_gas = Some(0),
        |h| h.parent_beacon_block_root = Some(B256::ZERO),
        |h| h.requests_hash = Some(B256::ZERO),
    ];
    for modify in variants {
        let mut block = supported_block();
        let signed_digest = crate::signature_hash(&block.header);
        modify(&mut block.header);
        assert_eq!(crate::signature_hash(&block.header), signed_digest);
        let (_, encoded) = encode(block);
        assert!(admission.authenticate(encoded).is_err());
    }
    let bad = ScrollMessage::new_block(NewBlock::new(
        Signature::new(U256::ONE, U256::ONE, false),
        supported_block(),
    ))
    .encoded();
    assert!(matches!(
        admission.authenticate(bad),
        Err(AdmissionError::Signature(_))
    ));
    assert_eq!(manager.events.blocks.len(), 1);
}

#[test]
fn unsupported_body_fields_cannot_reuse_a_supported_signed_header() {
    let (config, good) = signed_message();
    let (admission, _) = setup(config, 1);
    for withdrawals in [false, true] {
        let mut message = ScrollMessage::decode(&mut &good[..]).unwrap();
        let ScrollMessagePayload::NewBlock(block) = &mut message.payload;
        if withdrawals {
            block.block.body.withdrawals = Some(Default::default());
        } else {
            block.block.body.ommers.push(Header::default());
        }
        assert!(matches!(
            admission.authenticate(message.encoded()),
            Err(AdmissionError::Malformed)
        ));
    }
}

#[test]
fn borrowed_roots_match_the_existing_codec_across_index_boundaries_and_transaction_types() {
    let signature = Signature::new(U256::ONE, U256::ONE, false);
    let transactions = [
        TxLegacy::default().into_signed(signature).into(),
        TxEip2930::default().into_signed(signature).into(),
        TxEip1559::default().into_signed(signature).into(),
        TxEip7702::default().into_signed(signature).into(),
        dogeos_protocol_types::TxL1Message {
            input: Bytes::from_static(b"input"),
            ..Default::default()
        }
        .into(),
    ];
    for count in [0, 1, 2, 127, 128, 129, 256, 257] {
        let mut block = supported_block();
        block.body.transactions = transactions.iter().cycle().take(count).cloned().collect();
        let expected = block.body.clone();
        let (config, encoded) = encode(block);
        let (mut admission, mut manager) = setup(config, 1);
        send(&mut admission, encoded, PeerId::random());
        assert_eq!(
            manager.next().now_or_never().unwrap().unwrap().block.body,
            expected
        );
    }
}

#[test]
fn gas_limit_full_access_lists_and_authorizations_are_admitted_without_a_local_size_heuristic() {
    let secret = B256::repeat_byte(1);
    let mut block = supported_block();
    let gas = 21_000 + 5_600 * 2_400;
    for nonce in 0..2 {
        let tx = TxEip2930 {
            chain_id: 1,
            nonce,
            gas_price: 2,
            gas_limit: gas,
            to: Address::ZERO.into(),
            access_list: vec![
                AccessListItem {
                    address: Address::ZERO,
                    storage_keys: vec![]
                };
                5_600
            ]
            .into(),
            ..Default::default()
        };
        let signature = sign_message(secret, tx.signature_hash()).unwrap();
        block
            .body
            .transactions
            .push(tx.into_signed(signature).into());
    }
    block.header.gas_used = 2 * gas;
    assert!(block.header.gas_used <= block.header.gas_limit);
    for tx in &block.body.transactions {
        assert!(tx.length() < 128 * 1024);
    }
    let (config, encoded) = encode(block);
    let (mut admission, mut manager) = setup(config, 1);
    send(&mut admission, encoded, PeerId::random());
    assert_eq!(
        manager
            .next()
            .now_or_never()
            .unwrap()
            .unwrap()
            .block
            .body
            .transactions
            .len(),
        2
    );

    let authorization = Authorization {
        chain_id: U256::ONE,
        address: Address::ZERO,
        nonce: 0,
    };
    let signature = sign_message(secret, authorization.signature_hash()).unwrap();
    let tx = TxEip7702 {
        chain_id: 1,
        gas_limit: 21_000 + 1_199 * 25_000,
        max_fee_per_gas: 2,
        authorization_list: vec![authorization.into_signed(signature); 1_199],
        ..Default::default()
    };
    let signature = sign_message(secret, tx.signature_hash()).unwrap();
    let mut block = supported_block();
    block.header.gas_used = tx.gas_limit;
    assert!(block.header.gas_used <= block.header.gas_limit);
    block
        .body
        .transactions
        .push(tx.into_signed(signature).into());
    assert!(block.body.transactions[0].length() < 128 * 1024);
    let (_, encoded) = encode(block);
    send(&mut admission, encoded, PeerId::random());
    assert_eq!(
        manager
            .next()
            .now_or_never()
            .unwrap()
            .unwrap()
            .block
            .body
            .transactions
            .len(),
        1
    );
}

#[test]
fn waiting_peers_resume_in_order_and_retain_their_authenticated_blocks() {
    let (config, encoded) = signed_message();
    let (mut admission, mut manager) = setup(config, 1);
    send(&mut admission, encoded.clone(), PeerId::random());
    let mut second = admission.clone();
    let first_peer = PeerId::random();
    let second_peer = PeerId::random();
    let mut first = Some(admission.authenticate(encoded.clone()).unwrap());
    let mut next = Some(second.authenticate(encoded).unwrap());
    let waker = futures::task::noop_waker();
    let mut cx = Context::from_waker(&waker);
    assert!(
        admission
            .poll_send(&mut first, first_peer, &mut cx)
            .is_pending()
    );
    assert!(
        second
            .poll_send(&mut next, second_peer, &mut cx)
            .is_pending()
    );
    manager.next().now_or_never().unwrap().unwrap();
    assert!(
        second
            .poll_send(&mut next, second_peer, &mut cx)
            .is_pending()
    );
    assert!(matches!(
        admission.poll_send(&mut first, first_peer, &mut cx),
        Poll::Ready(Ok(()))
    ));
    assert_eq!(
        manager.next().now_or_never().unwrap().unwrap().peer_id,
        first_peer
    );
    assert!(matches!(
        second.poll_send(&mut next, second_peer, &mut cx),
        Poll::Ready(Ok(()))
    ));
    assert_eq!(
        manager.next().now_or_never().unwrap().unwrap().peer_id,
        second_peer
    );
}

#[test]
fn dropping_a_waiting_connection_releases_its_capacity_reservation() {
    let (config, encoded) = signed_message();
    let (mut admission, mut manager) = setup(config, 1);
    send(&mut admission, encoded.clone(), PeerId::random());
    let mut waiting = admission.clone();
    let mut pending = Some(waiting.authenticate(encoded.clone()).unwrap());
    let waker = futures::task::noop_waker();
    assert!(
        waiting
            .poll_send(
                &mut pending,
                PeerId::random(),
                &mut Context::from_waker(&waker)
            )
            .is_pending()
    );
    drop(waiting);
    drop(pending);
    manager.next().now_or_never().unwrap().unwrap();
    send(&mut admission, encoded, PeerId::random());
    assert_eq!(manager.events.blocks.len(), 1);
}
