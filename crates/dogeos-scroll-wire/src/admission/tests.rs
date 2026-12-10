use super::*;
use crate::{
    NewBlock, ScrollWireEvents, ScrollWireManager,
    connections::{Connections, PeerConnection},
};
use alloy_consensus::{SignableTransaction, TxEip2930, TxEip7702, TxLegacy};
use alloy_eips::eip7702::Authorization;
use alloy_primitives::{Address, Bytes, U256};
use alloy_rlp::Encodable;
use futures::FutureExt;
use reth_network_api::PeerId;
use reth_primitives_traits::crypto::secp256k1::{recover_signer, sign_message};

fn supported_block() -> dogeos_reth_primitives::DogeosBlock {
    let mut block = dogeos_reth_primitives::DogeosBlock::default();
    block.header.difficulty = U256::ONE;
    block.header.base_fee_per_gas = Some(1);
    block.header.gas_limit = 20_000_000;
    block
}

fn encode(
    block: dogeos_reth_primitives::DogeosBlock,
) -> (ScrollWireConfig, alloy_primitives::bytes::BytesMut) {
    let digest = crate::signature_hash(&block.header);
    let signature = sign_message(B256::repeat_byte(1), digest).unwrap();
    let signer = recover_signer(&signature, digest).unwrap();
    (
        ScrollWireConfig::new(true).with_authorized_signer(Some(signer)),
        ScrollMessage::new_block(NewBlock::new(signature, block)).encoded(),
    )
}

pub(crate) fn signed_message() -> (ScrollWireConfig, alloy_primitives::bytes::BytesMut) {
    encode(supported_block())
}

fn undecodable_message() -> alloy_primitives::bytes::BytesMut {
    let mut block = supported_block();
    let tx = TxLegacy::default().into_signed(Signature::new(U256::ONE, U256::ONE, false));
    block.body.transactions.push(tx.into());
    let (_, mut encoded) = encode(block);
    // The known legacy transaction ends with v=27, r=1, s=1. v=2 has valid RLP but is not a
    // supported legacy parity, so only full transaction decoding rejects this body.
    let position = encoded.len() - 4;
    assert_eq!(&encoded[position..], &[27, 1, 1, 0xc0]);
    encoded[position] = 2;
    encoded
}

fn setup(config: ScrollWireConfig, limits: Limits) -> (Admission, ScrollWireManager) {
    let (admission, blocks) = Admission::channel(config, limits);
    let manager = ScrollWireManager::new(ScrollWireEvents {
        blocks,
        connections: Connections::default(),
    });
    (admission, manager)
}

fn register(manager: &ScrollWireManager, admission: &Admission, peer_id: PeerId) -> PeerConnection {
    let (outbound, _receiver) = mpsc::unbounded_channel();
    manager
        .events
        .connections
        .register(peer_id, outbound, || PeerBudget::new(admission.limits))
}

fn consume(manager: &mut ScrollWireManager) -> ScrollWireEvent {
    (&mut *manager)
        .now_or_never()
        .expect("admitted block must be available")
}

#[test]
fn stalled_consumer_stays_bounded_and_overflow_drops() {
    let (config, message) = signed_message();
    let limits = Limits {
        count: 2,
        peer_count: 2,
        ..Limits::default()
    };
    let (admission, mut manager) = setup(config, limits);
    let peer = register(&manager, &admission, PeerId::random());
    for _ in 0..2 {
        assert_eq!(
            admission.receive(&peer, &message).unwrap(),
            AdmissionOutcome::Queued
        );
    }
    for _ in 0..8 {
        assert_eq!(
            admission.receive(&peer, &message).unwrap(),
            AdmissionOutcome::Dropped
        );
        assert_eq!(manager.events.blocks.len(), 2);
    }
    // A valid header with an undecodable body is dropped on overflow without running full decode.
    assert_eq!(
        admission.receive(&peer, &undecodable_message()).unwrap(),
        AdmissionOutcome::Dropped
    );
    consume(&mut manager);
    assert_eq!(
        admission.receive(&peer, &message).unwrap(),
        AdmissionOutcome::Queued
    );
}

#[test]
fn global_bytes_limit_independently_of_count_and_recover_on_consume_or_drop() {
    let (config, message) = signed_message();
    let charge = preflight(&message, config).unwrap().1 as usize;
    let limits = Limits {
        count: 4,
        bytes: charge,
        ..Limits::default()
    };
    let (admission, mut manager) = setup(config, limits);
    let peer = register(&manager, &admission, PeerId::random());
    assert_eq!(
        admission.receive(&peer, &message).unwrap(),
        AdmissionOutcome::Queued
    );
    assert_eq!(
        admission.receive(&peer, &message).unwrap(),
        AdmissionOutcome::Dropped
    );
    assert_eq!(manager.events.blocks.len(), 1);
    consume(&mut manager);
    assert_eq!(admission.bytes.available_permits(), charge);
    assert_eq!(
        admission.receive(&peer, &message).unwrap(),
        AdmissionOutcome::Queued
    );
    drop(manager);
    assert_eq!(admission.bytes.available_permits(), charge);
    assert_eq!(peer.budget.count.available_permits(), limits.peer_count);
    assert_eq!(peer.budget.bytes.available_permits(), limits.peer_bytes);
}

#[test]
fn peer_count_limit_leaves_room_for_another_peer_even_after_reconnect() {
    let (config, message) = signed_message();
    let limits = Limits {
        count: 3,
        peer_count: 1,
        ..Limits::default()
    };
    let (admission, mut manager) = setup(config, limits);
    let id = PeerId::random();
    let first = register(&manager, &admission, id);
    assert_eq!(
        admission.receive(&first, &message).unwrap(),
        AdmissionOutcome::Queued
    );
    drop(first);
    let reconnect = register(&manager, &admission, id);
    assert_eq!(
        admission.receive(&reconnect, &message).unwrap(),
        AdmissionOutcome::Dropped
    );
    let second = register(&manager, &admission, PeerId::random());
    assert_eq!(
        admission.receive(&second, &message).unwrap(),
        AdmissionOutcome::Queued
    );
    assert!(
        matches!(consume(&mut manager), ScrollWireEvent::NewBlock { peer_id, .. } if peer_id == id)
    );
    assert_eq!(
        admission.receive(&reconnect, &message).unwrap(),
        AdmissionOutcome::Queued
    );
}

#[test]
fn peer_bytes_limit_leaves_global_capacity_for_another_peer() {
    let (config, message) = signed_message();
    let charge = preflight(&message, config).unwrap().1 as usize;
    let limits = Limits {
        count: 4,
        bytes: charge * 4,
        peer_count: 4,
        peer_bytes: charge,
    };
    let (admission, manager) = setup(config, limits);
    let first = register(&manager, &admission, PeerId::random());
    let second = register(&manager, &admission, PeerId::random());
    assert_eq!(
        admission.receive(&first, &message).unwrap(),
        AdmissionOutcome::Queued
    );
    assert_eq!(
        admission.receive(&first, &message).unwrap(),
        AdmissionOutcome::Dropped
    );
    assert_eq!(
        admission.receive(&second, &message).unwrap(),
        AdmissionOutcome::Queued
    );
    assert_eq!(admission.bytes.available_permits(), charge * 2);
}

#[test]
fn connection_registration_and_close_work_when_block_capacity_is_full() {
    let (config, message) = signed_message();
    let limits = Limits {
        count: 1,
        ..Limits::default()
    };
    let (admission, mut manager) = setup(config, limits);
    let peer = register(&manager, &admission, PeerId::random());
    admission.receive(&peer, &message).unwrap();
    let id = PeerId::random();
    let (outbound, mut receiver) = mpsc::unbounded_channel();
    let second = manager
        .events
        .connections
        .register(id, outbound, || PeerBudget::new(limits));
    assert!(manager.is_connected(id));
    assert_eq!(
        admission.receive(&second, &message).unwrap(),
        AdmissionOutcome::Dropped
    );
    let announcement = NewBlock::new(
        Signature::new(U256::ONE, U256::ONE, false),
        supported_block(),
    );
    manager.announce_block(id, &announcement).unwrap();
    assert!(receiver.try_recv().is_ok());
    drop(second);
    assert!(!manager.is_connected(id));
    assert_eq!(manager.events.blocks.len(), 1);
}

#[test]
fn header_rules_and_signature_are_checked_even_when_capacity_is_full() {
    let (config, message) = signed_message();
    let limits = Limits {
        count: 1,
        ..Limits::default()
    };
    let (admission, manager) = setup(config, limits);
    let peer = register(&manager, &admission, PeerId::random());
    admission.receive(&peer, &message).unwrap();
    let bytes = admission.bytes.available_permits();
    let variants: [fn(&mut Header); 6] = [
        |header| header.extra_data = Bytes::from_static(b"noncanonical"),
        |header| header.withdrawals_root = Some(B256::ZERO),
        |header| header.blob_gas_used = Some(0),
        |header| header.excess_blob_gas = Some(0),
        |header| header.parent_beacon_block_root = Some(B256::ZERO),
        |header| header.requests_hash = Some(B256::ZERO),
    ];
    for (index, modify) in variants.into_iter().enumerate() {
        let mut block = supported_block();
        let signed_digest = crate::signature_hash(&block.header);
        modify(&mut block.header);
        assert_eq!(crate::signature_hash(&block.header), signed_digest);
        // The old digest does not cover these changes. Header validation (or header decoding for
        // optional fields with missing predecessors) rejects them before checking queue capacity.
        let (_, encoded) = encode(block);
        let result = admission.receive(&peer, &encoded);
        assert!(result.is_err(), "variant {index}: {result:?}");
    }
    let invalid = ScrollMessage::new_block(NewBlock::new(
        Signature::new(U256::ONE, U256::ONE, false),
        supported_block(),
    ))
    .encoded();
    assert!(matches!(
        admission.receive(&peer, &invalid),
        Err(AdmissionError::Signature(_))
    ));
    assert_eq!(admission.bytes.available_permits(), bytes);
    assert_eq!(manager.events.blocks.len(), 1);
}

#[test]
fn decode_failure_releases_every_partial_reservation() {
    let (config, _) = signed_message();
    let encoded = undecodable_message();
    let (admission, manager) = setup(config, Limits::default());
    let peer = register(&manager, &admission, PeerId::random());
    assert!(matches!(
        admission.receive(&peer, &encoded),
        Err(AdmissionError::Malformed)
    ));
    assert_eq!(admission.bytes.available_permits(), MAX_QUEUED_BLOCK_BYTES);
    assert_eq!(
        peer.budget.count.available_permits(),
        MAX_PEER_QUEUED_BLOCKS
    );
    assert_eq!(
        peer.budget.bytes.available_permits(),
        MAX_PEER_QUEUED_BLOCK_BYTES
    );
    assert_eq!(manager.events.blocks.len(), 0);
    assert_eq!(admission.sender.capacity(), MAX_QUEUED_BLOCKS);
}

fn typed_block(entries: usize) -> dogeos_reth_primitives::DogeosBlock {
    let signature = Signature::new(U256::ONE, U256::ONE, false);
    let mut block = supported_block();
    block.body.transactions.push(
        TxEip2930 {
            access_list: vec![AccessListItem {
                address: Address::ZERO,
                storage_keys: vec![B256::ZERO; entries],
            }]
            .into(),
            input: Bytes::from(vec![1; 120 * 1024]),
            ..Default::default()
        }
        .into_signed(signature)
        .into(),
    );
    block.body.transactions.push(
        TxEip7702 {
            authorization_list: vec![
                Authorization {
                    chain_id: U256::ONE,
                    address: Address::ZERO,
                    nonce: 0,
                }
                .into_signed(signature);
                entries
            ],
            ..Default::default()
        }
        .into_signed(signature)
        .into(),
    );
    block
}

#[test]
fn typed_nested_allocations_are_charged_and_roundtrip() {
    let (config, baseline) = encode(typed_block(0));
    let baseline_charge = preflight(&baseline, config).unwrap().1 as usize;
    let expected = typed_block(5);
    let (_, encoded) = encode(expected.clone());
    let charge = preflight(&encoded, config).unwrap().1 as usize;
    // Inspecting only the typed envelope would miss the added keys and authorization list items.
    assert!(charge - baseline_charge >= 5 * 4 * ELEMENT_BYTES);
    assert!(charge < MAX_DECODED_BLOCK_BYTES);
    let (admission, mut manager) = setup(config, Limits::default());
    let peer = register(&manager, &admission, PeerId::random());
    assert_eq!(
        admission.receive(&peer, &encoded).unwrap(),
        AdmissionOutcome::Queued
    );
    let ScrollWireEvent::NewBlock { block, .. } = consume(&mut manager) else {
        panic!("expected block event")
    };
    assert_eq!(block, expected);
}

#[test]
fn depth_and_decoded_allocation_limits_reject_before_full_decode() {
    let mut nested = vec![0x80];
    for _ in 0..MAX_RLP_DEPTH + 2 {
        let mut next = Vec::new();
        alloy_rlp::Header {
            list: true,
            payload_length: nested.len(),
        }
        .encode(&mut next);
        next.extend_from_slice(&nested);
        nested = next;
    }
    assert!(matches!(
        charge_rlp(&nested, 0, &mut 0),
        Err(AdmissionError::Malformed)
    ));

    // Empty transaction lists are structurally RLP but cannot decode as transactions. A dense
    // body exceeding the decoded allocation charge must be dropped before any full-body decode.
    let block = supported_block();
    let digest = crate::signature_hash(&block.header);
    let signature = sign_message(B256::repeat_byte(1), digest).unwrap();
    let (config, _) = signed_message();
    let count = MAX_DECODED_BLOCK_BYTES / (4 * ELEMENT_BYTES) + 1;
    let mut body = Vec::new();
    block.header.encode(&mut body);
    alloy_rlp::Header {
        list: true,
        payload_length: count,
    }
    .encode(&mut body);
    body.extend(std::iter::repeat_n(0xc0, count));
    body.push(0xc0);
    let mut announcement = Vec::new();
    signature.as_rsy().as_slice().encode(&mut announcement);
    alloy_rlp::Header {
        list: true,
        payload_length: body.len(),
    }
    .encode(&mut announcement);
    announcement.extend_from_slice(&body);
    let mut encoded = vec![0];
    alloy_rlp::Header {
        list: true,
        payload_length: announcement.len(),
    }
    .encode(&mut encoded);
    encoded.extend_from_slice(&announcement);
    let (admission, manager) = setup(config, Limits::default());
    let peer = register(&manager, &admission, PeerId::random());
    assert_eq!(
        admission.receive(&peer, &encoded).unwrap(),
        AdmissionOutcome::Dropped
    );
    assert_eq!(manager.events.blocks.len(), 0);
    assert_eq!(admission.bytes.available_permits(), MAX_QUEUED_BLOCK_BYTES);
}

#[test]
fn ordinary_block_with_payload_and_many_transactions_fits_default_allocation_limit() {
    let mut block = supported_block();
    let signature = Signature::new(U256::ONE, U256::ONE, false);
    let tx = TxLegacy {
        to: Address::ZERO.into(),
        ..Default::default()
    };
    block.body.transactions = vec![tx.into_signed(signature).into(); 950];
    block.body.transactions.push(
        TxLegacy {
            input: Bytes::from(vec![1; 120 * 1024]),
            to: Address::ZERO.into(),
            ..Default::default()
        }
        .into_signed(signature)
        .into(),
    );
    let (config, encoded) = encode(block);
    assert!(preflight(&encoded, config).unwrap().1 as usize <= MAX_DECODED_BLOCK_BYTES);
}

#[test]
fn l1_message_input_and_temporary_hash_encoding_are_charged() {
    let mut block = supported_block();
    block.body.transactions.push(
        dogeos_protocol_types::TxL1Message {
            input: Bytes::from(vec![7; 120 * 1024]),
            ..Default::default()
        }
        .into(),
    );
    let expected = block.clone();
    let (config, encoded) = encode(block);
    let charge = preflight(&encoded, config).unwrap().1 as usize;
    assert!(charge >= 2 * encoded.len());
    let (admission, mut manager) = setup(config, Limits::default());
    let peer = register(&manager, &admission, PeerId::random());
    assert_eq!(
        admission.receive(&peer, &encoded).unwrap(),
        AdmissionOutcome::Queued
    );
    let ScrollWireEvent::NewBlock { block, .. } = consume(&mut manager) else {
        panic!("expected block event")
    };
    assert_eq!(block, expected);
}
