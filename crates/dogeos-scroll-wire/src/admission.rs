use crate::{
    BlockSignatureError, ScrollWireConfig, ScrollWireEvent,
    connections::PeerConnection,
    protocol::{ScrollMessage, ScrollMessagePayload},
    verify_block_signature,
};
use alloy_consensus::Header;
use alloy_eips::{eip2930::AccessListItem, eip7702::SignedAuthorization};
use alloy_primitives::{B256, Signature};
use alloy_rlp::Decodable;
use dogeos_reth_consensus::DogeosConsensus;
use dogeos_reth_primitives::ScrollTransactionSigned;
use reth_consensus::{ConsensusError, HeaderValidator};
use reth_primitives_traits::SealedHeader;
use std::{mem::size_of, sync::Arc};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};

/// Local admission limits, not consensus limits. Bytes charge a conservative decoded allocation
/// bound, including vector growth. At most one additional consumed block is held by the importer.
pub const MAX_DECODED_BLOCK_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_QUEUED_BLOCK_BYTES: usize = 4 * MAX_DECODED_BLOCK_BYTES;
pub const MAX_QUEUED_BLOCKS: usize = 32;
pub const MAX_PEER_QUEUED_BLOCK_BYTES: usize = MAX_DECODED_BLOCK_BYTES;
pub const MAX_PEER_QUEUED_BLOCKS: usize = 4;

const MAX_WIRE_BYTES: usize = 16 * 1024 * 1024;
// The supported empty-extra-data, pre-withdrawals header fits within 1 KiB. Check the encoded
// length before Header::decode, which would otherwise allocate attacker-provided extra_data.
const MAX_HEADER_BYTES: usize = 1024;
const MAX_RLP_DEPTH: usize = 8;
const ELEMENT_BYTES: usize = if size_of::<Header>() > size_of::<ScrollTransactionSigned>() {
    size_of::<Header>()
} else {
    size_of::<ScrollTransactionSigned>()
};
// The decoder allocates vectors of these elements. Keep the allocation bound valid if types grow.
const _: () = assert!(size_of::<AccessListItem>() <= ELEMENT_BYTES);
const _: () = assert!(size_of::<SignedAuthorization>() <= ELEMENT_BYTES);
const _: () = assert!(size_of::<B256>() <= ELEMENT_BYTES);

#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) count: usize,
    pub(crate) bytes: usize,
    pub(crate) peer_count: usize,
    pub(crate) peer_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            count: MAX_QUEUED_BLOCKS,
            bytes: MAX_QUEUED_BLOCK_BYTES,
            peer_count: MAX_PEER_QUEUED_BLOCKS,
            peer_bytes: MAX_PEER_QUEUED_BLOCK_BYTES,
        }
    }
}

#[derive(Debug)]
pub(crate) struct PeerBudget {
    count: Arc<Semaphore>,
    bytes: Arc<Semaphore>,
}

impl PeerBudget {
    pub(crate) fn new(limits: Limits) -> Self {
        Self {
            count: Arc::new(Semaphore::new(limits.peer_count)),
            bytes: Arc::new(Semaphore::new(limits.peer_bytes)),
        }
    }
}

#[derive(Debug)]
struct Reservation {
    _global_bytes: OwnedSemaphorePermit,
    _peer_bytes: OwnedSemaphorePermit,
    _peer_count: OwnedSemaphorePermit,
    // Keep the same peer budget discoverable across reconnects while queued blocks retain it.
    _peer: Arc<PeerBudget>,
}

#[derive(Debug)]
pub(crate) struct QueuedBlock {
    event: ScrollWireEvent,
    _reservation: Reservation,
}

impl QueuedBlock {
    pub(crate) fn consume(self) -> ScrollWireEvent {
        self.event
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Admission {
    sender: mpsc::Sender<QueuedBlock>,
    bytes: Arc<Semaphore>,
    config: ScrollWireConfig,
    pub(crate) limits: Limits,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum AdmissionOutcome {
    Queued,
    Dropped,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum AdmissionError {
    #[error("malformed block announcement")]
    Malformed,
    #[error("block exceeds local allocation limit")]
    TooLarge,
    #[error(transparent)]
    Header(#[from] ConsensusError),
    #[error(transparent)]
    Signature(#[from] BlockSignatureError),
}

impl Admission {
    pub(crate) fn channel(
        config: ScrollWireConfig,
        limits: Limits,
    ) -> (Self, mpsc::Receiver<QueuedBlock>) {
        let (sender, receiver) = mpsc::channel(limits.count);
        (
            Self {
                sender,
                bytes: Arc::new(Semaphore::new(limits.bytes)),
                config,
                limits,
            },
            receiver,
        )
    }

    pub(crate) fn receive(
        &self,
        peer: &PeerConnection,
        message: &[u8],
    ) -> Result<AdmissionOutcome, AdmissionError> {
        let (signature, charge) = match preflight(message, self.config) {
            Ok(checked) => checked,
            Err(AdmissionError::TooLarge) => return Ok(AdmissionOutcome::Dropped),
            Err(error) => return Err(error),
        };
        // Every reservation is nonblocking and precedes full-body decoding. Partial acquisition
        // and all decoding failures release permits through RAII.
        let Ok(slot) = self.sender.try_reserve() else {
            return Ok(AdmissionOutcome::Dropped);
        };
        let Ok(global_bytes) = self.bytes.clone().try_acquire_many_owned(charge) else {
            return Ok(AdmissionOutcome::Dropped);
        };
        let Ok(peer_bytes) = peer.budget.bytes.clone().try_acquire_many_owned(charge) else {
            return Ok(AdmissionOutcome::Dropped);
        };
        let Ok(peer_count) = peer.budget.count.clone().try_acquire_owned() else {
            return Ok(AdmissionOutcome::Dropped);
        };
        let reservation = Reservation {
            _global_bytes: global_bytes,
            _peer_bytes: peer_bytes,
            _peer_count: peer_count,
            _peer: peer.budget.clone(),
        };
        let mut encoded = message;
        let decoded = ScrollMessage::decode(&mut encoded).ok_or(AdmissionError::Malformed)?;
        if !encoded.is_empty() {
            return Err(AdmissionError::Malformed);
        }
        let ScrollMessagePayload::NewBlock(block) = decoded.payload;
        slot.send(QueuedBlock {
            event: ScrollWireEvent::new_block(peer.peer_id, block.block, signature),
            _reservation: reservation,
        });
        Ok(AdmissionOutcome::Queued)
    }
}

/// Borrow one RLP item, without the list allocations made by decode_raw().
fn item<'a>(input: &mut &'a [u8]) -> Result<(bool, &'a [u8], &'a [u8]), AdmissionError> {
    let original = *input;
    let header = alloy_rlp::Header::decode(input).map_err(|_| AdmissionError::Malformed)?;
    let (payload, remaining) = input.split_at(header.payload_length);
    *input = remaining;
    Ok((
        header.list,
        &original[..original.len() - remaining.len()],
        payload,
    ))
}

fn list<'a>(input: &mut &'a [u8]) -> Result<(&'a [u8], &'a [u8]), AdmissionError> {
    let (is_list, encoded, payload) = item(input)?;
    if !is_list {
        return Err(AdmissionError::Malformed);
    }
    Ok((encoded, payload))
}

fn add_charge(total: &mut usize, bytes: usize) -> Result<(), AdmissionError> {
    *total = total.checked_add(bytes).ok_or(AdmissionError::TooLarge)?;
    if *total > MAX_DECODED_BLOCK_BYTES {
        return Err(AdmissionError::TooLarge);
    }
    Ok(())
}

fn charge_rlp(mut encoded: &[u8], depth: usize, total: &mut usize) -> Result<(), AdmissionError> {
    if depth > MAX_RLP_DEPTH {
        return Err(AdmissionError::Malformed);
    }
    while !encoded.is_empty() {
        let (is_list, _, payload) = item(&mut encoded)?;
        // Vec::decode starts empty and pushes. Four element slots per RLP node cover its minimum
        // allocation and the simultaneous old/new buffers during geometric growth. This also
        // covers access-list items, storage keys, authorizations and per-allocation overhead.
        add_charge(total, 4 * ELEMENT_BYTES)?;
        if is_list {
            charge_rlp(payload, depth + 1, total)?;
        }
    }
    Ok(())
}

fn preflight(message: &[u8], config: ScrollWireConfig) -> Result<(Signature, u32), AdmissionError> {
    if message.len() > MAX_WIRE_BYTES {
        return Err(AdmissionError::TooLarge);
    }
    let Some((&0, mut input)) = message.split_first() else {
        return Err(AdmissionError::Malformed);
    };
    let (_, mut announcement) = list(&mut input)?;
    if !input.is_empty() {
        return Err(AdmissionError::Malformed);
    }
    let (is_list, _, raw_signature) = item(&mut announcement)?;
    if is_list {
        return Err(AdmissionError::Malformed);
    }
    let signature = Signature::from_raw(raw_signature).map_err(|_| AdmissionError::Malformed)?;
    let (_, mut block) = list(&mut announcement)?;
    if !announcement.is_empty() {
        return Err(AdmissionError::Malformed);
    }
    let (header, _) = list(&mut block)?;
    if header.len() > MAX_HEADER_BYTES {
        return Err(AdmissionError::TooLarge);
    }
    let header = Header::decode(&mut &header[..]).map_err(|_| AdmissionError::Malformed)?;
    DogeosConsensus.validate_header(&SealedHeader::new_unhashed(header.clone()))?;
    verify_block_signature(&header, &signature, config.authorized_signer())?;

    // These are the existing supported-body shape rules; no omitted fields may allocate a body.
    let (_, mut transactions) = list(&mut block)?;
    let (_, ommers) = list(&mut block)?;
    if !ommers.is_empty() || !block.is_empty() {
        return Err(AdmissionError::Malformed);
    }
    // Two wire lengths cover copied byte payloads plus the temporary encoding used to hash an
    // L1 message during decoding. Fixed transaction slots and all nested RLP nodes cover decoded
    // objects and vector spare capacity. This is an admission charge, not RSS.
    let mut charge = size_of::<QueuedBlock>();
    add_charge(
        &mut charge,
        message
            .len()
            .checked_mul(2)
            .ok_or(AdmissionError::TooLarge)?,
    )?;
    while !transactions.is_empty() {
        let (is_list, encoded, payload) = item(&mut transactions)?;
        add_charge(&mut charge, 4 * size_of::<ScrollTransactionSigned>())?;
        let encoded = if is_list {
            encoded
        } else {
            let Some((&(1 | 2 | 4 | 0x7e), inner)) = payload.split_first() else {
                return Err(AdmissionError::Malformed);
            };
            let mut remainder = inner;
            list(&mut remainder)?;
            if !remainder.is_empty() {
                return Err(AdmissionError::Malformed);
            }
            inner
        };
        charge_rlp(encoded, 0, &mut charge)?;
    }
    Ok((
        signature,
        u32::try_from(charge).map_err(|_| AdmissionError::TooLarge)?,
    ))
}

#[cfg(test)]
pub(crate) mod tests;
