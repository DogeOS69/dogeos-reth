use crate::{
    BlockSignatureError, ScrollWireConfig, ScrollWireEvent,
    protocol::{ScrollMessage, ScrollMessagePayload},
    verify_block_signature,
};
use alloy_consensus::{EMPTY_ROOT_HASH, Header};
use alloy_primitives::{B256, Signature, bytes::BytesMut};
use alloy_rlp::Decodable;
use alloy_trie::{HashBuilder, Nibbles};
use dogeos_reth_consensus::DogeosConsensus;
use reth_consensus::ConsensusError;
use reth_network_api::PeerId;
use std::task::{Context, Poll};
use tokio::sync::mpsc;
use tokio_util::sync::PollSender;

/// Only authenticated blocks occupy this queue. Saturation applies backpressure without dropping.
pub const MAX_QUEUED_BLOCKS: usize = 32;
const MAX_WIRE_BYTES: usize = 16 * 1024 * 1024;
// Supported empty-extra-data headers fit within 1 KiB. Check before decoding extra_data.
const MAX_HEADER_BYTES: usize = 1024;

#[derive(Debug)]
pub(crate) struct AuthenticatedBlock {
    encoded: BytesMut,
    signature: Signature,
    number: u64,
    hash: B256,
    waiting: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct Admission {
    sender: PollSender<ScrollWireEvent>,
    config: ScrollWireConfig,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum AdmissionError {
    #[error("malformed block announcement")]
    Malformed,
    #[error("announcement exceeds the transport or supported header size")]
    TooLarge,
    #[error("transaction root mismatch for block {number} ({hash})")]
    TransactionsRoot { number: u64, hash: B256 },
    #[error("block importer channel closed")]
    Closed,
    #[error(transparent)]
    Header(#[from] ConsensusError),
    #[error(transparent)]
    Signature(#[from] BlockSignatureError),
}

impl Admission {
    pub(crate) fn channel(
        config: ScrollWireConfig,
        capacity: usize,
    ) -> (Self, mpsc::Receiver<ScrollWireEvent>) {
        let (sender, receiver) = mpsc::channel(capacity);
        (
            Self {
                sender: PollSender::new(sender),
                config,
            },
            receiver,
        )
    }

    pub(crate) fn authenticate(
        &self,
        encoded: BytesMut,
    ) -> Result<AuthenticatedBlock, AdmissionError> {
        let (header, signature) = preflight(&encoded, self.config)?;
        Ok(AuthenticatedBlock {
            hash: header.hash_slow(),
            number: header.number,
            signature,
            encoded,
            waiting: false,
        })
    }

    pub(crate) fn poll_send(
        &mut self,
        pending: &mut Option<AuthenticatedBlock>,
        peer_id: PeerId,
        cx: &mut Context<'_>,
    ) -> Poll<Result<(), AdmissionError>> {
        let Some(block) = pending.as_mut() else {
            return Poll::Ready(Ok(()));
        };
        match self.sender.poll_reserve(cx) {
            Poll::Pending => {
                // Once per retained announcement, rather than on every capacity wake/poll.
                if !block.waiting {
                    tracing::debug!(target: "dogeos::scroll_wire", %peer_id,
                        block_number = block.number, block_hash = %block.hash,
                        reason = "queue_full", "retaining authenticated block until queue capacity returns");
                    block.waiting = true;
                }
                return Poll::Pending;
            }
            Poll::Ready(Err(_)) => return Poll::Ready(Err(AdmissionError::Closed)),
            Poll::Ready(Ok(())) => {}
        }
        let block = pending.take().expect("pending authenticated block");
        // Full-body decoding starts only after authenticating its signed root and reserving a slot.
        let mut encoded = &block.encoded[..];
        let Some(message) = ScrollMessage::decode(&mut encoded).filter(|_| encoded.is_empty())
        else {
            self.sender.abort_send();
            return Poll::Ready(Err(AdmissionError::Malformed));
        };
        let ScrollMessagePayload::NewBlock(message) = message.payload;
        let event = ScrollWireEvent::new(peer_id, message.block, block.signature);
        Poll::Ready(
            self.sender
                .send_item(event)
                .map_err(|_| AdmissionError::Closed),
        )
    }
}

/// Borrow one RLP item without allocating a list of child references.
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

fn transaction<'a>(input: &mut &'a [u8]) -> Result<&'a [u8], AdmissionError> {
    let (is_list, encoded, payload) = item(input)?;
    // Legacy transactions commit their list encoding; typed transactions commit type || RLP,
    // without the outer RLP string used by the block's transaction list.
    Ok(if is_list { encoded } else { payload })
}

fn add_transaction(builder: &mut HashBuilder, index: usize, encoded: &[u8]) {
    let key = alloy_rlp::encode_fixed_size(&index);
    builder.add_leaf(Nibbles::unpack(&key), encoded);
}

fn transactions_root(mut transactions: &[u8]) -> Result<B256, AdmissionError> {
    if transactions.is_empty() {
        return Ok(EMPTY_ROOT_HASH);
    }
    let zero = transaction(&mut transactions)?;
    let mut builder = HashBuilder::default();
    let mut index = 1;
    // RLP trie-key order is 1..127, 0, 128... (the encoding of zero is 0x80). Retain just
    // the borrowed zero slice, avoiding a transaction-count-sized allocation before authentication.
    while !transactions.is_empty() {
        if index == 128 {
            add_transaction(&mut builder, 0, zero);
        }
        add_transaction(&mut builder, index, transaction(&mut transactions)?);
        index += 1;
    }
    if index <= 128 {
        add_transaction(&mut builder, 0, zero);
    }
    Ok(builder.root())
}

fn preflight(
    message: &[u8],
    config: ScrollWireConfig,
) -> Result<(Header, Signature), AdmissionError> {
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
    DogeosConsensus.validate_header_shape(&header)?;
    verify_block_signature(&header, &signature, config.authorized_signer())?;
    let (_, transactions) = list(&mut block)?;
    let (_, ommers) = list(&mut block)?;
    if !ommers.is_empty() || !block.is_empty() {
        return Err(AdmissionError::Malformed);
    }
    if transactions_root(transactions)? != header.transactions_root {
        return Err(AdmissionError::TransactionsRoot {
            number: header.number,
            hash: header.hash_slow(),
        });
    }
    Ok((header, signature))
}

#[cfg(test)]
pub(crate) mod tests;
