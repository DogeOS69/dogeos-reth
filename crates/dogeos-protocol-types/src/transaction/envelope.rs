use crate::{ScrollPooledTransaction, ScrollTxType, ScrollTypedTransaction, TxL1Message};
use core::hash::Hash;

use alloy_consensus::{
    Sealable, Sealed, Signed, Transaction, TxEip1559, TxEip2930, TxEip7702, TxEip8141, TxLegacy,
    Typed2718,
    error::ValueError,
    transaction::{RlpEcdsaDecodableTx, TxHashRef},
};
use alloy_eips::{
    eip2718::{Decodable2718, Eip2718Error, Eip2718Result, Encodable2718, IsTyped2718},
    eip2930::AccessList,
    eip7702::SignedAuthorization,
};
use alloy_primitives::{Address, B256, Bytes, Signature, TxHash, TxKind, U256};
use alloy_rlp::{Decodable, Encodable};
#[cfg(feature = "reth-codec")]
use reth_codecs::{
    __private::bytes::BufMut,
    Compact,
    alloy::transaction::{CompactEnvelope, Envelope, FromTxCompact, ToTxCompact},
};

/// The Ethereum [EIP-2718] Transaction Envelope, modified for Scroll chains.
///
/// # Note:
///
/// This enum distinguishes between tagged and untagged legacy transactions, as
/// the in-protocol merkle tree may commit to EITHER 0-prefixed or raw.
/// Therefore we must ensure that encoding returns the precise byte-array that
/// was decoded, preserving the presence or absence of the `TransactionType`
/// flag.
///
/// [EIP-2718]: https://eips.ethereum.org/EIPS/eip-2718
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(
        into = "serde_from::TaggedTxEnvelope",
        from = "serde_from::MaybeTaggedTxEnvelope"
    )
)]
#[cfg_attr(
    all(any(test, feature = "arbitrary"), feature = "k256"),
    derive(arbitrary::Arbitrary)
)]
pub enum ScrollTxEnvelope {
    /// An untagged [`TxLegacy`].
    Legacy(Signed<TxLegacy>),
    /// A [`TxEip2930`] tagged with type 1.
    Eip2930(Signed<TxEip2930>),
    /// A [`TxEip1559`] tagged with type 2.
    Eip1559(Signed<TxEip1559>),
    /// EIP-7702 transaction
    Eip7702(Signed<TxEip7702>),
    /// EIP-8141 has no outer signature; authorization runs in its frames.
    Eip8141(Sealed<TxEip8141>),
    /// A [`TxL1Message`] tagged with type 0x7E.
    L1Message(Sealed<TxL1Message>),
}

impl From<Signed<TxLegacy>> for ScrollTxEnvelope {
    fn from(v: Signed<TxLegacy>) -> Self {
        Self::Legacy(v)
    }
}

impl From<Signed<TxEip2930>> for ScrollTxEnvelope {
    fn from(v: Signed<TxEip2930>) -> Self {
        Self::Eip2930(v)
    }
}

impl From<Signed<TxEip1559>> for ScrollTxEnvelope {
    fn from(v: Signed<TxEip1559>) -> Self {
        Self::Eip1559(v)
    }
}

impl From<Signed<TxEip7702>> for ScrollTxEnvelope {
    fn from(v: Signed<TxEip7702>) -> Self {
        Self::Eip7702(v)
    }
}

impl From<Sealed<TxEip8141>> for ScrollTxEnvelope {
    fn from(tx: Sealed<TxEip8141>) -> Self {
        Self::Eip8141(tx)
    }
}
impl From<TxEip8141> for ScrollTxEnvelope {
    fn from(tx: TxEip8141) -> Self {
        Self::Eip8141(tx.seal_slow())
    }
}
impl From<TxL1Message> for ScrollTxEnvelope {
    fn from(v: TxL1Message) -> Self {
        v.seal_slow().into()
    }
}

impl From<Sealed<TxL1Message>> for ScrollTxEnvelope {
    fn from(v: Sealed<TxL1Message>) -> Self {
        Self::L1Message(v)
    }
}

impl From<Signed<ScrollTypedTransaction>> for ScrollTxEnvelope {
    fn from(value: Signed<ScrollTypedTransaction>) -> Self {
        let (tx, sig, hash) = value.into_parts();
        match tx {
            ScrollTypedTransaction::Legacy(tx_legacy) => {
                let tx = Signed::new_unchecked(tx_legacy, sig, hash);
                Self::Legacy(tx)
            }
            ScrollTypedTransaction::Eip2930(tx_eip2930) => {
                let tx = Signed::new_unchecked(tx_eip2930, sig, hash);
                Self::Eip2930(tx)
            }
            ScrollTypedTransaction::Eip1559(tx_eip1559) => {
                let tx = Signed::new_unchecked(tx_eip1559, sig, hash);
                Self::Eip1559(tx)
            }
            ScrollTypedTransaction::Eip7702(tx_eip7702) => {
                let tx = Signed::new_unchecked(tx_eip7702, sig, hash);
                Self::Eip7702(tx)
            }
            ScrollTypedTransaction::Eip8141(tx) => Self::Eip8141(Sealed::new_unchecked(tx, hash)),
            ScrollTypedTransaction::L1Message(tx) => {
                Self::L1Message(Sealed::new_unchecked(tx, hash))
            }
        }
    }
}

impl Typed2718 for ScrollTxEnvelope {
    fn ty(&self) -> u8 {
        match self {
            Self::Legacy(tx) => tx.tx().ty(),
            Self::Eip2930(tx) => tx.tx().ty(),
            Self::Eip1559(tx) => tx.tx().ty(),
            Self::Eip7702(tx) => tx.tx().ty(),
            Self::Eip8141(tx) => tx.ty(),
            Self::L1Message(tx) => tx.ty(),
        }
    }
}

impl IsTyped2718 for ScrollTxEnvelope {
    fn is_type(type_id: u8) -> bool {
        matches!(type_id, 1 | 2 | 4 | 6 | crate::L1_MESSAGE_TX_TYPE_ID)
    }
}

impl Transaction for ScrollTxEnvelope {
    fn max_fee_per_gas_u256(&self) -> U256 {
        match self {
            Self::Eip8141(tx) => tx.max_fee_per_gas_u256(),
            _ => U256::from(self.max_fee_per_gas()),
        }
    }

    fn max_priority_fee_per_gas_u256(&self) -> Option<U256> {
        match self {
            Self::Eip8141(tx) => tx.max_priority_fee_per_gas_u256(),
            _ => self.max_priority_fee_per_gas().map(U256::from),
        }
    }

    fn frame_transaction(&self) -> Option<&TxEip8141> {
        match self {
            Self::Eip8141(tx) => Some(tx),
            _ => None,
        }
    }

    fn chain_id(&self) -> Option<u64> {
        match self {
            Self::Legacy(tx) => tx.tx().chain_id(),
            Self::Eip2930(tx) => tx.tx().chain_id(),
            Self::Eip1559(tx) => tx.tx().chain_id(),
            Self::Eip7702(tx) => tx.tx().chain_id(),
            Self::Eip8141(tx) => tx.chain_id(),
            Self::L1Message(tx) => tx.chain_id(),
        }
    }

    fn nonce(&self) -> u64 {
        match self {
            Self::Legacy(tx) => tx.tx().nonce(),
            Self::Eip2930(tx) => tx.tx().nonce(),
            Self::Eip1559(tx) => tx.tx().nonce(),
            Self::Eip7702(tx) => tx.tx().nonce(),
            Self::Eip8141(tx) => tx.nonce(),
            Self::L1Message(tx) => tx.nonce(),
        }
    }

    fn gas_limit(&self) -> u64 {
        match self {
            Self::Legacy(tx) => tx.tx().gas_limit(),
            Self::Eip2930(tx) => tx.tx().gas_limit(),
            Self::Eip1559(tx) => tx.tx().gas_limit(),
            Self::Eip7702(tx) => tx.tx().gas_limit(),
            Self::Eip8141(tx) => tx.gas_limit(),
            Self::L1Message(tx) => tx.gas_limit(),
        }
    }

    fn gas_price(&self) -> Option<u128> {
        match self {
            Self::Legacy(tx) => tx.tx().gas_price(),
            Self::Eip2930(tx) => tx.tx().gas_price(),
            Self::Eip1559(tx) => tx.tx().gas_price(),
            Self::Eip7702(tx) => tx.tx().gas_price(),
            Self::Eip8141(tx) => tx.gas_price(),
            Self::L1Message(tx) => tx.gas_price(),
        }
    }

    fn max_fee_per_gas(&self) -> u128 {
        match self {
            Self::Legacy(tx) => tx.tx().max_fee_per_gas(),
            Self::Eip2930(tx) => tx.tx().max_fee_per_gas(),
            Self::Eip1559(tx) => tx.tx().max_fee_per_gas(),
            Self::Eip7702(tx) => tx.tx().max_fee_per_gas(),
            Self::Eip8141(tx) => tx.max_fee_per_gas(),
            Self::L1Message(tx) => tx.max_fee_per_gas(),
        }
    }

    fn max_priority_fee_per_gas(&self) -> Option<u128> {
        match self {
            Self::Legacy(tx) => tx.tx().max_priority_fee_per_gas(),
            Self::Eip2930(tx) => tx.tx().max_priority_fee_per_gas(),
            Self::Eip1559(tx) => tx.tx().max_priority_fee_per_gas(),
            Self::Eip7702(tx) => tx.tx().max_priority_fee_per_gas(),
            Self::Eip8141(tx) => tx.max_priority_fee_per_gas(),
            Self::L1Message(tx) => tx.max_priority_fee_per_gas(),
        }
    }

    fn max_fee_per_blob_gas(&self) -> Option<u128> {
        match self {
            Self::Legacy(tx) => tx.tx().max_fee_per_blob_gas(),
            Self::Eip2930(tx) => tx.tx().max_fee_per_blob_gas(),
            Self::Eip1559(tx) => tx.tx().max_fee_per_blob_gas(),
            Self::Eip7702(tx) => tx.tx().max_fee_per_blob_gas(),
            Self::Eip8141(tx) => tx.max_fee_per_blob_gas(),
            Self::L1Message(tx) => tx.max_fee_per_blob_gas(),
        }
    }

    fn priority_fee_or_price_u256(&self) -> U256 {
        self.max_priority_fee_per_gas_u256()
            .unwrap_or_else(|| U256::from(self.priority_fee_or_price()))
    }
    fn priority_fee_or_price(&self) -> u128 {
        match self {
            Self::Legacy(tx) => tx.tx().priority_fee_or_price(),
            Self::Eip2930(tx) => tx.tx().priority_fee_or_price(),
            Self::Eip1559(tx) => tx.tx().priority_fee_or_price(),
            Self::Eip7702(tx) => tx.tx().priority_fee_or_price(),
            Self::Eip8141(tx) => tx.priority_fee_or_price(),
            Self::L1Message(tx) => tx.priority_fee_or_price(),
        }
    }

    fn to(&self) -> Option<Address> {
        match self {
            Self::Legacy(tx) => tx.tx().to(),
            Self::Eip2930(tx) => tx.tx().to(),
            Self::Eip1559(tx) => tx.tx().to(),
            Self::Eip7702(tx) => tx.tx().to(),
            Self::Eip8141(tx) => tx.to(),
            Self::L1Message(tx) => tx.to(),
        }
    }

    fn kind(&self) -> TxKind {
        match self {
            Self::Legacy(tx) => tx.tx().kind(),
            Self::Eip2930(tx) => tx.tx().kind(),
            Self::Eip1559(tx) => tx.tx().kind(),
            Self::Eip7702(tx) => tx.tx().kind(),
            Self::Eip8141(tx) => tx.kind(),
            Self::L1Message(tx) => tx.kind(),
        }
    }

    fn value(&self) -> U256 {
        match self {
            Self::Legacy(tx) => tx.tx().value(),
            Self::Eip2930(tx) => tx.tx().value(),
            Self::Eip1559(tx) => tx.tx().value(),
            Self::Eip7702(tx) => tx.tx().value(),
            Self::Eip8141(tx) => tx.value(),
            Self::L1Message(tx) => tx.value(),
        }
    }

    fn input(&self) -> &Bytes {
        match self {
            Self::Legacy(tx) => tx.tx().input(),
            Self::Eip2930(tx) => tx.tx().input(),
            Self::Eip1559(tx) => tx.tx().input(),
            Self::Eip7702(tx) => tx.tx().input(),
            Self::Eip8141(tx) => tx.input(),
            Self::L1Message(tx) => tx.input(),
        }
    }

    fn access_list(&self) -> Option<&AccessList> {
        match self {
            Self::Legacy(tx) => tx.tx().access_list(),
            Self::Eip2930(tx) => tx.tx().access_list(),
            Self::Eip1559(tx) => tx.tx().access_list(),
            Self::Eip7702(tx) => tx.tx().access_list(),
            Self::Eip8141(tx) => tx.access_list(),
            Self::L1Message(tx) => tx.access_list(),
        }
    }

    fn blob_versioned_hashes(&self) -> Option<&[B256]> {
        match self {
            Self::Legacy(tx) => tx.tx().blob_versioned_hashes(),
            Self::Eip2930(tx) => tx.tx().blob_versioned_hashes(),
            Self::Eip1559(tx) => tx.tx().blob_versioned_hashes(),
            Self::Eip7702(tx) => tx.tx().blob_versioned_hashes(),
            Self::Eip8141(tx) => tx.blob_versioned_hashes(),
            Self::L1Message(tx) => tx.blob_versioned_hashes(),
        }
    }

    fn authorization_list(&self) -> Option<&[SignedAuthorization]> {
        match self {
            Self::Legacy(tx) => tx.tx().authorization_list(),
            Self::Eip2930(tx) => tx.tx().authorization_list(),
            Self::Eip1559(tx) => tx.tx().authorization_list(),
            Self::Eip7702(tx) => tx.tx().authorization_list(),
            Self::Eip8141(tx) => tx.authorization_list(),
            Self::L1Message(tx) => tx.authorization_list(),
        }
    }

    fn is_dynamic_fee(&self) -> bool {
        match self {
            Self::Legacy(tx) => tx.tx().is_dynamic_fee(),
            Self::Eip2930(tx) => tx.tx().is_dynamic_fee(),
            Self::Eip1559(tx) => tx.tx().is_dynamic_fee(),
            Self::Eip7702(tx) => tx.tx().is_dynamic_fee(),
            Self::Eip8141(tx) => tx.is_dynamic_fee(),
            Self::L1Message(tx) => tx.is_dynamic_fee(),
        }
    }

    fn effective_gas_price(&self, base_fee: Option<u64>) -> u128 {
        match self {
            Self::Legacy(tx) => tx.tx().effective_gas_price(base_fee),
            Self::Eip2930(tx) => tx.tx().effective_gas_price(base_fee),
            Self::Eip1559(tx) => tx.tx().effective_gas_price(base_fee),
            Self::Eip7702(tx) => tx.tx().effective_gas_price(base_fee),
            Self::Eip8141(tx) => tx.effective_gas_price(base_fee),
            Self::L1Message(tx) => tx.effective_gas_price(base_fee),
        }
    }

    fn is_create(&self) -> bool {
        match self {
            Self::Legacy(tx) => tx.tx().is_create(),
            Self::Eip2930(tx) => tx.tx().is_create(),
            Self::Eip1559(tx) => tx.tx().is_create(),
            Self::Eip7702(tx) => tx.tx().is_create(),
            Self::Eip8141(tx) => tx.is_create(),
            Self::L1Message(tx) => tx.is_create(),
        }
    }
}

impl ScrollTxEnvelope {
    /// Returns the self-authorized frame payload.
    pub const fn as_eip8141(&self) -> Option<&Sealed<TxEip8141>> {
        match self {
            Self::Eip8141(tx) => Some(tx),
            _ => None,
        }
    }
    /// Returns true if the transaction is a legacy transaction.
    #[inline]
    pub const fn is_legacy(&self) -> bool {
        matches!(self, Self::Legacy(_))
    }

    /// Returns true if the transaction is an EIP-2930 transaction.
    #[inline]
    pub const fn is_eip2930(&self) -> bool {
        matches!(self, Self::Eip2930(_))
    }

    /// Returns true if the transaction is an EIP-1559 transaction.
    #[inline]
    pub const fn is_eip1559(&self) -> bool {
        matches!(self, Self::Eip1559(_))
    }

    /// Returns true if the transaction is an EIP-7702 transaction.
    #[inline]
    pub const fn is_eip7702(&self) -> bool {
        matches!(self, Self::Eip7702(_))
    }

    /// Returns true if the transaction is a deposit transaction.
    #[inline]
    pub const fn is_l1_message(&self) -> bool {
        matches!(self, Self::L1Message(_))
    }

    /// Returns the [`TxLegacy`] variant if the transaction is a legacy transaction.
    pub const fn as_legacy(&self) -> Option<&Signed<TxLegacy>> {
        match self {
            Self::Legacy(tx) => Some(tx),
            _ => None,
        }
    }

    /// Returns the [`TxEip2930`] variant if the transaction is an EIP-2930 transaction.
    pub const fn as_eip2930(&self) -> Option<&Signed<TxEip2930>> {
        match self {
            Self::Eip2930(tx) => Some(tx),
            _ => None,
        }
    }

    /// Returns the [`TxEip1559`] variant if the transaction is an EIP-1559 transaction.
    pub const fn as_eip1559(&self) -> Option<&Signed<TxEip1559>> {
        match self {
            Self::Eip1559(tx) => Some(tx),
            _ => None,
        }
    }

    /// Returns the [`TxEip7702`] variant if the transaction is an EIP-1559 transaction.
    pub const fn as_eip7702(&self) -> Option<&Signed<TxEip7702>> {
        match self {
            Self::Eip7702(tx) => Some(tx),
            _ => None,
        }
    }

    /// Returns the [`TxL1Message`] variant if the transaction is a deposit transaction.
    pub const fn as_l1_message(&self) -> Option<&Sealed<TxL1Message>> {
        match self {
            Self::L1Message(tx) => Some(tx),
            _ => None,
        }
    }

    /// Return the [`ScrollTxType`] of the inner txn.
    pub const fn tx_type(&self) -> ScrollTxType {
        match self {
            Self::Legacy(_) => ScrollTxType::Legacy,
            Self::Eip2930(_) => ScrollTxType::Eip2930,
            Self::Eip1559(_) => ScrollTxType::Eip1559,
            Self::Eip7702(_) => ScrollTxType::Eip7702,
            Self::Eip8141(_) => ScrollTxType::Eip8141,
            Self::L1Message(_) => ScrollTxType::L1Message,
        }
    }

    /// Return the length of the inner txn, including type byte length
    pub fn eip2718_encoded_length(&self) -> usize {
        match self {
            Self::Legacy(t) => t.eip2718_encoded_length(),
            Self::Eip2930(t) => t.eip2718_encoded_length(),
            Self::Eip1559(t) => t.eip2718_encoded_length(),
            Self::Eip7702(t) => t.eip2718_encoded_length(),
            Self::Eip8141(t) => t.encode_2718_len(),
            Self::L1Message(t) => t.eip2718_encoded_length(),
        }
    }

    /// Returns the signature for the transaction.
    pub const fn signature(&self) -> Option<Signature> {
        match self {
            Self::Legacy(t) => Some(*t.signature()),
            Self::Eip2930(t) => Some(*t.signature()),
            Self::Eip1559(t) => Some(*t.signature()),
            Self::Eip7702(t) => Some(*t.signature()),
            Self::Eip8141(_) => None,
            Self::L1Message(_) => None,
        }
    }

    /// Converts the [`ScrollTxEnvelope`] into a [`ScrollPooledTransaction`], returns an error if
    /// the transaction is a L1 message.
    pub fn try_into_pooled(self) -> Result<ScrollPooledTransaction, ValueError<Self>> {
        match self {
            Self::Legacy(tx) => Ok(tx.into()),
            Self::Eip2930(tx) => Ok(tx.into()),
            Self::Eip1559(tx) => Ok(tx.into()),
            Self::Eip7702(tx) => Ok(tx.into()),
            Self::Eip8141(tx) => Ok(tx.into()),
            Self::L1Message(tx) => Err(ValueError::new(tx.into(), "L1 messages cannot be pooled")),
        }
    }
}

/// A Scroll chain transaction.
pub trait ScrollTransaction {
    /// Returns true if the transaction is a L1 message.
    fn is_l1_message(&self) -> bool;
    /// Returns the queue index if the transaction is a L1 message, None otherwise.
    fn queue_index(&self) -> Option<u64>;
}

impl ScrollTransaction for ScrollTxEnvelope {
    fn is_l1_message(&self) -> bool {
        match self {
            Self::Legacy(_) | Self::Eip2930(_) | Self::Eip1559(_) | Self::Eip7702(_) => false,
            Self::Eip8141(_) => false,
            Self::L1Message(_) => true,
        }
    }

    fn queue_index(&self) -> Option<u64> {
        match self {
            Self::Legacy(_) | Self::Eip2930(_) | Self::Eip1559(_) | Self::Eip7702(_) => None,
            Self::Eip8141(_) => None,
            Self::L1Message(tx) => Some(tx.queue_index),
        }
    }
}

#[cfg(feature = "reth-codec")]
impl ToTxCompact for ScrollTxEnvelope {
    fn to_tx_compact(&self, buf: &mut (impl BufMut + AsMut<[u8]>)) {
        match self {
            Self::Legacy(tx) => tx.tx().to_compact(buf),
            Self::Eip2930(tx) => tx.tx().to_compact(buf),
            Self::Eip1559(tx) => tx.tx().to_compact(buf),
            Self::Eip7702(tx) => tx.tx().to_compact(buf),
            Self::Eip8141(tx) => tx.to_compact(buf),
            Self::L1Message(tx) => tx.to_compact(buf),
        };
    }
}

#[cfg(feature = "reth-codec")]
impl FromTxCompact for ScrollTxEnvelope {
    type TxType = ScrollTxType;

    fn from_tx_compact(buf: &[u8], tx_type: ScrollTxType, signature: Signature) -> (Self, &[u8]) {
        match tx_type {
            ScrollTxType::Legacy => {
                let (tx, buf) = TxLegacy::from_compact(buf, buf.len());
                let tx = Signed::new_unhashed(tx, signature);
                (Self::Legacy(tx), buf)
            }
            ScrollTxType::Eip2930 => {
                let (tx, buf) = TxEip2930::from_compact(buf, buf.len());
                let tx = Signed::new_unhashed(tx, signature);
                (Self::Eip2930(tx), buf)
            }
            ScrollTxType::Eip1559 => {
                let (tx, buf) = TxEip1559::from_compact(buf, buf.len());
                let tx = Signed::new_unhashed(tx, signature);
                (Self::Eip1559(tx), buf)
            }
            ScrollTxType::Eip7702 => {
                let (tx, buf) = TxEip7702::from_compact(buf, buf.len());
                let tx = Signed::new_unhashed(tx, signature);
                (Self::Eip7702(tx), buf)
            }
            ScrollTxType::Eip8141 => {
                let (tx, buf) = TxEip8141::from_compact(buf, buf.len());
                (Self::Eip8141(tx.seal_slow()), buf)
            }
            ScrollTxType::L1Message => {
                let (tx, buf) = TxL1Message::from_compact(buf, buf.len());
                let tx = Sealed::new(tx);
                (Self::L1Message(tx), buf)
            }
        }
    }
}

impl TxHashRef for ScrollTxEnvelope {
    fn tx_hash(&self) -> &TxHash {
        match self {
            Self::Legacy(tx) => tx.hash(),
            Self::Eip2930(tx) => tx.hash(),
            Self::Eip1559(tx) => tx.hash(),
            Self::Eip7702(tx) => tx.hash(),
            Self::Eip8141(tx) => tx.hash_ref(),
            Self::L1Message(tx) => tx.hash_ref(),
        }
    }
}

#[cfg(feature = "reth-codec")]
const L1_MESSAGE_SIGNATURE: Signature = Signature::new(U256::ZERO, U256::ZERO, false);

#[cfg(feature = "reth-codec")]
impl Envelope for ScrollTxEnvelope {
    fn signature(&self) -> Option<&Signature> {
        Some(match self {
            Self::Legacy(tx) => tx.signature(),
            Self::Eip2930(tx) => tx.signature(),
            Self::Eip1559(tx) => tx.signature(),
            Self::Eip7702(tx) => tx.signature(),
            Self::Eip8141(_) => return None,
            Self::L1Message(_) => &L1_MESSAGE_SIGNATURE,
        })
    }

    fn tx_type(&self) -> Self::TxType {
        Self::tx_type(self)
    }
}

#[cfg(feature = "reth-codec")]
impl Compact for ScrollTxEnvelope {
    fn to_compact<B>(&self, buf: &mut B) -> usize
    where
        B: BufMut + AsMut<[u8]>,
    {
        CompactEnvelope::to_compact(self, buf)
    }

    fn from_compact(buf: &[u8], len: usize) -> (Self, &[u8]) {
        CompactEnvelope::from_compact(buf, len)
    }
}

#[cfg(feature = "reth-codec")]
reth_codecs::impl_compression_for_compact!(ScrollTxEnvelope);

impl Encodable for ScrollTxEnvelope {
    fn encode(&self, out: &mut dyn alloy_rlp::BufMut) {
        self.network_encode(out)
    }

    fn length(&self) -> usize {
        self.network_len()
    }
}

impl Decodable for ScrollTxEnvelope {
    fn decode(buf: &mut &[u8]) -> alloy_rlp::Result<Self> {
        Ok(Self::network_decode(buf)?)
    }
}

impl Decodable2718 for ScrollTxEnvelope {
    fn typed_decode(ty: u8, buf: &mut &[u8]) -> Eip2718Result<Self> {
        match ty
            .try_into()
            .map_err(|_| Eip2718Error::UnexpectedType(ty))?
        {
            ScrollTxType::Eip2930 => Ok(Self::Eip2930(TxEip2930::rlp_decode_signed(buf)?)),
            ScrollTxType::Eip1559 => Ok(Self::Eip1559(TxEip1559::rlp_decode_signed(buf)?)),
            ScrollTxType::Eip7702 => Ok(Self::Eip7702(TxEip7702::rlp_decode_signed(buf)?)),
            ScrollTxType::Eip8141 => Ok(Self::Eip8141(TxEip8141::decode(buf)?.seal_slow())),
            ScrollTxType::L1Message => Ok(Self::L1Message(TxL1Message::decode(buf)?.seal_slow())),
            ScrollTxType::Legacy => Err(alloy_rlp::Error::Custom(
                "type-0 eip2718 transactions are not supported",
            )
            .into()),
        }
    }

    fn fallback_decode(buf: &mut &[u8]) -> Eip2718Result<Self> {
        Ok(Self::Legacy(TxLegacy::rlp_decode_signed(buf)?))
    }
}

impl Encodable2718 for ScrollTxEnvelope {
    fn type_flag(&self) -> Option<u8> {
        match self {
            Self::Legacy(_) => None,
            Self::Eip2930(_) => Some(ScrollTxType::Eip2930 as u8),
            Self::Eip1559(_) => Some(ScrollTxType::Eip1559 as u8),
            Self::Eip7702(_) => Some(ScrollTxType::Eip7702 as u8),
            Self::Eip8141(_) => Some(ScrollTxType::Eip8141 as u8),
            Self::L1Message(_) => Some(ScrollTxType::L1Message as u8),
        }
    }

    fn encode_2718_len(&self) -> usize {
        self.eip2718_encoded_length()
    }

    fn encode_2718(&self, out: &mut dyn alloy_rlp::BufMut) {
        match self {
            // Legacy transactions have no difference between network and 2718
            Self::Legacy(tx) => tx.eip2718_encode(out),
            Self::Eip2930(tx) => {
                tx.eip2718_encode(out);
            }
            Self::Eip1559(tx) => {
                tx.eip2718_encode(out);
            }
            Self::Eip7702(tx) => {
                tx.eip2718_encode(out);
            }
            Self::Eip8141(tx) => tx.encode_2718(out),
            Self::L1Message(tx) => {
                tx.eip2718_encode(out);
            }
        }
    }

    fn trie_hash(&self) -> B256 {
        match self {
            Self::Eip8141(tx) => tx.inner().trie_hash(),
            _ => *self.tx_hash(),
        }
    }

    fn canonical_hash(&self) -> B256 {
        *self.tx_hash()
    }
}

#[cfg(feature = "k256")]
impl alloy_consensus::transaction::SignerRecoverable for ScrollTxEnvelope {
    fn recover_signer(&self) -> Result<Address, alloy_consensus::crypto::RecoveryError> {
        let signature_hash = match self {
            Self::Legacy(tx) => tx.signature_hash(),
            Self::Eip2930(tx) => tx.signature_hash(),
            Self::Eip1559(tx) => tx.signature_hash(),
            Self::Eip7702(tx) => tx.signature_hash(),
            Self::Eip8141(tx) => return Ok(tx.sender),
            Self::L1Message(tx) => return Ok(tx.sender),
        };
        let signature = self
            .signature()
            .expect("handled L1 message in previous match");
        alloy_consensus::crypto::secp256k1::recover_signer(&signature, signature_hash)
    }

    fn recover_signer_unchecked(&self) -> Result<Address, alloy_consensus::crypto::RecoveryError> {
        let signature_hash = match self {
            Self::Legacy(tx) => tx.signature_hash(),
            Self::Eip2930(tx) => tx.signature_hash(),
            Self::Eip1559(tx) => tx.signature_hash(),
            Self::Eip7702(tx) => tx.signature_hash(),
            Self::Eip8141(tx) => return Ok(tx.sender),
            Self::L1Message(tx) => return Ok(tx.sender),
        };
        let signature = self
            .signature()
            .expect("handled L1 message in previous match");
        alloy_consensus::crypto::secp256k1::recover_signer_unchecked(&signature, signature_hash)
    }
}

#[cfg(feature = "serde")]
mod serde_from {
    //! NB: Why do we need this?
    //!
    //! Because the tag may be missing, we need an abstraction over tagged (with
    //! type) and untagged (always legacy). This is [`MaybeTaggedTxEnvelope`].
    //!
    //! The tagged variant is [`TaggedTxEnvelope`], which always has a type tag.
    //!
    //! We serialize via [`TaggedTxEnvelope`] and deserialize via
    //! [`MaybeTaggedTxEnvelope`].
    use super::*;

    #[derive(Debug, serde::Deserialize)]
    #[serde(untagged)]
    pub(crate) enum MaybeTaggedTxEnvelope {
        Tagged(TaggedTxEnvelope),
        #[serde(with = "alloy_consensus::transaction::signed_legacy_serde")]
        Untagged(Signed<TxLegacy>),
    }

    #[derive(Debug, serde::Serialize, serde::Deserialize)]
    #[serde(tag = "type")]
    pub(crate) enum TaggedTxEnvelope {
        #[serde(
            rename = "0x0",
            alias = "0x00",
            with = "alloy_consensus::transaction::signed_legacy_serde"
        )]
        Legacy(Signed<TxLegacy>),
        #[serde(rename = "0x1", alias = "0x01")]
        Eip2930(Signed<TxEip2930>),
        #[serde(rename = "0x2", alias = "0x02")]
        Eip1559(Signed<TxEip1559>),
        #[serde(rename = "0x4", alias = "0x04")]
        Eip7702(Signed<TxEip7702>),
        #[serde(rename = "0x6", alias = "0x06")]
        Eip8141(Sealed<TxEip8141>),
        #[serde(
            rename = "0x7e",
            alias = "0x7E",
            serialize_with = "crate::serde_l1_message_tx_rpc"
        )]
        L1Message(Sealed<TxL1Message>),
    }

    impl From<MaybeTaggedTxEnvelope> for ScrollTxEnvelope {
        fn from(value: MaybeTaggedTxEnvelope) -> Self {
            match value {
                MaybeTaggedTxEnvelope::Tagged(tagged) => tagged.into(),
                MaybeTaggedTxEnvelope::Untagged(tx) => Self::Legacy(tx),
            }
        }
    }

    impl From<TaggedTxEnvelope> for ScrollTxEnvelope {
        fn from(value: TaggedTxEnvelope) -> Self {
            match value {
                TaggedTxEnvelope::Legacy(signed) => Self::Legacy(signed),
                TaggedTxEnvelope::Eip2930(signed) => Self::Eip2930(signed),
                TaggedTxEnvelope::Eip1559(signed) => Self::Eip1559(signed),
                TaggedTxEnvelope::Eip7702(signed) => Self::Eip7702(signed),
                TaggedTxEnvelope::Eip8141(tx) => Self::Eip8141(tx),
                TaggedTxEnvelope::L1Message(tx) => Self::L1Message(tx),
            }
        }
    }

    impl From<ScrollTxEnvelope> for TaggedTxEnvelope {
        fn from(value: ScrollTxEnvelope) -> Self {
            match value {
                ScrollTxEnvelope::Legacy(signed) => Self::Legacy(signed),
                ScrollTxEnvelope::Eip2930(signed) => Self::Eip2930(signed),
                ScrollTxEnvelope::Eip1559(signed) => Self::Eip1559(signed),
                ScrollTxEnvelope::Eip7702(signed) => Self::Eip7702(signed),
                ScrollTxEnvelope::Eip8141(tx) => Self::Eip8141(tx),
                ScrollTxEnvelope::L1Message(tx) => Self::L1Message(tx),
            }
        }
    }
}

/// Bincode-compatible serde implementation for `ScrollTxEnvelope`.
#[cfg(all(feature = "serde", feature = "serde-bincode-compat"))]
pub(super) mod serde_bincode_compat {
    use crate::TxL1Message;

    use alloy_consensus::{
        Sealed, Signed,
        transaction::serde_bincode_compat::{TxEip1559, TxEip2930, TxEip7702, TxLegacy},
    };
    use alloy_primitives::{B256, Signature};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use serde_with::{DeserializeAs, SerializeAs};

    /// Bincode-compatible representation of an `ScrollTxEnvelope`.
    #[derive(Debug, Serialize, Deserialize)]
    pub enum ScrollTxEnvelope<'a> {
        /// Legacy variant.
        Legacy {
            /// Transaction signature.
            signature: Signature,
            /// Borrowed legacy transaction data.
            transaction: TxLegacy<'a>,
        },
        /// EIP-2930 variant.
        Eip2930 {
            /// Transaction signature.
            signature: Signature,
            /// Borrowed EIP-2930 transaction data.
            transaction: TxEip2930<'a>,
        },
        /// EIP-1559 variant.
        Eip1559 {
            /// Transaction signature.
            signature: Signature,
            /// Borrowed EIP-1559 transaction data.
            transaction: TxEip1559<'a>,
        },
        /// EIP-7702 variant.
        Eip7702 {
            /// Transaction signature.
            signature: Signature,
            /// Borrowed EIP-7702 transaction data.
            transaction: TxEip7702<'a>,
        },
        /// L1 message variant.
        TxL1Message {
            /// Precomputed hash.
            hash: B256,
            /// Borrowed deposit transaction data.
            transaction: TxL1Message,
        },
        // Append new variants to preserve historical bincode discriminants.
        /// Frame transaction, encoded canonically for bincode compatibility.
        Eip8141(alloy_consensus::transaction::serde_bincode_compat::TxEip8141<'a>),
    }

    impl<'a> From<&'a super::ScrollTxEnvelope> for ScrollTxEnvelope<'a> {
        fn from(value: &'a super::ScrollTxEnvelope) -> Self {
            match value {
                super::ScrollTxEnvelope::Legacy(signed_legacy) => Self::Legacy {
                    signature: *signed_legacy.signature(),
                    transaction: signed_legacy.tx().into(),
                },
                super::ScrollTxEnvelope::Eip2930(signed_2930) => Self::Eip2930 {
                    signature: *signed_2930.signature(),
                    transaction: signed_2930.tx().into(),
                },
                super::ScrollTxEnvelope::Eip1559(signed_1559) => Self::Eip1559 {
                    signature: *signed_1559.signature(),
                    transaction: signed_1559.tx().into(),
                },
                super::ScrollTxEnvelope::Eip7702(signed_7702) => Self::Eip7702 {
                    signature: *signed_7702.signature(),
                    transaction: signed_7702.tx().into(),
                },
                super::ScrollTxEnvelope::Eip8141(tx) => Self::Eip8141(tx.inner().into()),
                super::ScrollTxEnvelope::L1Message(sealed_l1_message) => Self::TxL1Message {
                    hash: sealed_l1_message.seal(),
                    transaction: sealed_l1_message.inner().clone(),
                },
            }
        }
    }

    impl<'a> From<ScrollTxEnvelope<'a>> for super::ScrollTxEnvelope {
        fn from(value: ScrollTxEnvelope<'a>) -> Self {
            match value {
                ScrollTxEnvelope::Legacy {
                    signature,
                    transaction,
                } => Self::Legacy(Signed::new_unhashed(transaction.into(), signature)),
                ScrollTxEnvelope::Eip2930 {
                    signature,
                    transaction,
                } => Self::Eip2930(Signed::new_unhashed(transaction.into(), signature)),
                ScrollTxEnvelope::Eip1559 {
                    signature,
                    transaction,
                } => Self::Eip1559(Signed::new_unhashed(transaction.into(), signature)),
                ScrollTxEnvelope::Eip7702 {
                    signature,
                    transaction,
                } => Self::Eip7702(Signed::new_unhashed(transaction.into(), signature)),
                ScrollTxEnvelope::Eip8141(tx) => Self::Eip8141(Sealed::new(tx.into())),
                ScrollTxEnvelope::TxL1Message { hash, transaction } => {
                    Self::L1Message(Sealed::new_unchecked(transaction, hash))
                }
            }
        }
    }

    impl SerializeAs<super::ScrollTxEnvelope> for ScrollTxEnvelope<'_> {
        fn serialize_as<S>(
            source: &super::ScrollTxEnvelope,
            serializer: S,
        ) -> Result<S::Ok, S::Error>
        where
            S: Serializer,
        {
            let borrowed = ScrollTxEnvelope::from(source);
            borrowed.serialize(serializer)
        }
    }

    impl<'de> DeserializeAs<'de, super::ScrollTxEnvelope> for ScrollTxEnvelope<'de> {
        fn deserialize_as<D>(deserializer: D) -> Result<super::ScrollTxEnvelope, D::Error>
        where
            D: Deserializer<'de>,
        {
            let borrowed = ScrollTxEnvelope::deserialize(deserializer)?;
            Ok(borrowed.into())
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use arbitrary::Arbitrary;
        use rand::Rng;
        use serde::{Deserialize, Serialize};
        use serde_with::serde_as;

        #[test]
        fn bincode_preserves_l1_discriminant_and_frame_payload() {
            let old = super::super::ScrollTxEnvelope::from(crate::TxL1Message::default());
            let bytes = bincode::serialize(&ScrollTxEnvelope::from(&old)).unwrap();
            assert_eq!(&bytes[..4], &4u32.to_le_bytes());
            let frame = super::super::ScrollTxEnvelope::from(alloy_consensus::TxEip8141 {
                chain_id: 20,
                sender: alloy_primitives::Address::repeat_byte(0xa0),
                frames: vec![alloy_eips::eip8141::Frame::default()],
                ..Default::default()
            });
            let encoded = bincode::serialize(&ScrollTxEnvelope::from(&frame)).unwrap();
            let decoded: ScrollTxEnvelope<'_> = bincode::deserialize(&encoded).unwrap();
            assert_eq!(super::super::ScrollTxEnvelope::from(decoded), frame);
        }

        /// Tests a bincode round-trip for `ScrollTxEnvelope` using an arbitrary instance.
        #[test]
        fn test_scroll_tx_envelope_bincode_roundtrip_arbitrary() {
            #[serde_as]
            #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
            struct Data {
                // Use the bincode-compatible representation defined in this module.
                #[serde_as(as = "ScrollTxEnvelope<'_>")]
                envelope: super::super::ScrollTxEnvelope,
            }

            let mut bytes = [0u8; 1024];
            rand::rng().fill(bytes.as_mut_slice());
            let data = Data {
                envelope: super::super::ScrollTxEnvelope::arbitrary(
                    &mut arbitrary::Unstructured::new(&bytes),
                )
                .unwrap(),
            };

            let encoded = bincode::serialize(&data).unwrap();
            let decoded: Data = bincode::deserialize(&encoded).unwrap();
            assert_eq!(decoded, data);
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate alloc;
    use super::*;
    use alloc::vec;
    use alloy_primitives::{Address, Bytes, U256, hex};

    #[test]
    fn devnet_one_proof_preserves_rpc_id_and_network_hash_across_encodings() {
        use alloy_consensus::SignableTransaction;

        // Independently RLP-encoded secp256k1 claim with a 65-byte witness.
        // Signing sets the proof flag to 0x40 and replaces the witness with its
        // big-endian u32 length (00 00 00 41) before hashing with SHAKE256.
        let raw = hex!(
            "06f8d001c007941111111111111111111111111111111111111111f8aff8a20380"
            "9400000000000000000000000000000000000081a1c4820c1c8080b8832020"
            "0000000000000000000000001111111111111111111111111111111111111111"
            "0000000000000000000000000000000000000000000000000000000000000000"
            "0707070707070707070707070707070707070707070707070707070707070707"
            "070707070707070707070707070707070707070707070707070707070707070707"
            "ca010380c4822710808000c5830186a001c0"
        );
        let rpc_id = B256::from(hex!(
            "69c41ff677996b0ad141b68c1ad66fa80ddd289aad8f35b90bb7232b0790df9b"
        ));
        let network_hash = alloy_primitives::keccak256(raw);
        let envelope = ScrollTxEnvelope::decode_2718_exact(&raw).unwrap();
        let typed = ScrollTypedTransaction::from(envelope.clone());
        assert_eq!(SignableTransaction::signature_hash(&typed), rpc_id);
        assert_eq!(*envelope.tx_hash(), rpc_id);
        assert_eq!(envelope.canonical_hash(), rpc_id);
        assert_eq!(envelope.trie_hash(), network_hash);

        let pooled = ScrollPooledTransaction::decode_2718_exact(&raw).unwrap();
        assert_eq!(envelope.clone().try_into_pooled().unwrap(), pooled);
        assert_eq!(pooled.signature_hash(), rpc_id);
        assert_eq!(*pooled.tx_hash(), network_hash);
        assert_eq!(pooled.canonical_hash(), network_hash);
        assert_eq!(pooled.clone().into_scroll_envelope(), envelope);
        assert_eq!(*pooled.into_envelope().tx_hash(), rpc_id);

        #[cfg(feature = "reth-codec")]
        {
            let mut bytes = vec![];
            let len = Compact::to_compact(&envelope, &mut bytes);
            let (stored, rest) = <ScrollTxEnvelope as Compact>::from_compact(&bytes, len);
            assert!(rest.is_empty());
            assert_eq!(*stored.tx_hash(), rpc_id);
            assert_eq!(stored.encoded_2718(), raw);
        }
    }

    #[test]
    fn frame_encoding_matches_upstream_and_recovers_explicit_sender() {
        let payload = TxEip8141 {
            chain_id: 20,
            sender: Address::repeat_byte(0xa0),
            frames: vec![alloy_eips::eip8141::Frame::default()],
            fees: alloy_eips::eip8141::TransactionFees {
                max_fee: U256::MAX,
                max_priority_fee_per_gas: U256::ONE,
            },
            ..Default::default()
        };
        let envelope: ScrollTxEnvelope = payload.clone().into();
        let upstream = alloy_consensus::TxEnvelope::Eip8141(payload.clone().seal_slow());
        let encoded = envelope.encoded_2718();
        assert_eq!(encoded, upstream.encoded_2718());
        assert_eq!(envelope.tx_hash(), upstream.tx_hash());
        assert_eq!(
            ScrollTxEnvelope::decode_2718(&mut encoded.as_slice()).unwrap(),
            envelope
        );
        assert_eq!(
            alloy_consensus::transaction::SignerRecoverable::recover_signer(&envelope).unwrap(),
            payload.sender
        );
        let pooled = ScrollPooledTransaction::try_from(envelope.clone()).unwrap();
        assert_eq!(pooled.encoded_2718(), encoded);
        #[cfg(feature = "serde")]
        assert_eq!(
            serde_json::from_str::<ScrollTxEnvelope>(&serde_json::to_string(&envelope).unwrap())
                .unwrap(),
            envelope
        );
        #[cfg(feature = "reth-codec")]
        {
            let mut bytes = vec![];
            let len = Compact::to_compact(&envelope, &mut bytes);
            let (decoded, rest) = <ScrollTxEnvelope as Compact>::from_compact(&bytes, len);
            assert!(rest.is_empty());
            assert_eq!(decoded, envelope);
        }
    }

    #[test]
    fn test_tx_gas_limit() {
        let tx = TxL1Message {
            gas_limit: 1,
            ..Default::default()
        };
        let tx_envelope = ScrollTxEnvelope::L1Message(tx.seal_slow());
        assert_eq!(tx_envelope.gas_limit(), 1);
    }

    #[test]
    fn test_encode_decode_l1_message() {
        let tx = TxL1Message {
            queue_index: 1,
            gas_limit: 2,
            to: Address::left_padding_from(&[3]),
            sender: Address::left_padding_from(&[4]),
            value: U256::from(4_u64),
            input: Bytes::from(vec![5]),
        };
        let tx_envelope = ScrollTxEnvelope::L1Message(tx.seal_slow());
        let encoded = tx_envelope.encoded_2718();
        let decoded = ScrollTxEnvelope::decode_2718(&mut encoded.as_ref()).unwrap();
        assert_eq!(encoded.len(), tx_envelope.encode_2718_len());
        assert_eq!(decoded, tx_envelope);
    }

    #[test]
    #[cfg(feature = "serde")]
    fn test_serde_roundtrip_l1_message() {
        let tx = TxL1Message {
            queue_index: 11,
            gas_limit: u64::MAX,
            sender: Address::random(),
            to: Address::random(),
            value: U256::MAX,
            input: Bytes::new(),
        };
        let tx_envelope = ScrollTxEnvelope::L1Message(tx.seal_slow());

        let serialized = serde_json::to_string(&tx_envelope).unwrap();
        let deserialized: ScrollTxEnvelope = serde_json::from_str(&serialized).unwrap();

        assert_eq!(tx_envelope, deserialized);
    }

    #[test]
    fn eip2718_l1_message_decode() {
        // <https://scrollscan.com/tx/0xace7103cc22a372c81cda04e15442a721cd3d5d64eda2e1578ba310d91597d97>
        let b = hex!(
            "7ef9015a830e7991831e848094781e90f1c8fc4611c9b7497c3b47f99ef6969cbc80b901248ef1332e000000000000000000000000c186fa914353c44b2e33ebe05f21846f1048beda0000000000000000000000003bad7ad0728f9917d1bf08af5782dcbd516cdd96000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000e799100000000000000000000000000000000000000000000000000000000000000a00000000000000000000000000000000000000000000000000000000000000044493a4f8411b3f3d662006b9bf68884e71f1fc0f8ea04e4cb188354738202c3e34a473b93000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000947885bcbd5cecef1336b5300fb5186a12ddd8c478"
        );

        let tx = ScrollTxEnvelope::decode_2718(&mut b[..].as_ref()).unwrap();
        tx.as_l1_message().unwrap();
    }

    #[test]
    fn eip1559_decode() {
        use alloy_consensus::SignableTransaction;
        use alloy_primitives::Signature;
        let tx = TxEip1559 {
            chain_id: 1u64,
            nonce: 2,
            max_fee_per_gas: 3,
            max_priority_fee_per_gas: 4,
            gas_limit: 5,
            to: Address::left_padding_from(&[6]).into(),
            value: U256::from(7_u64),
            input: vec![8].into(),
            access_list: Default::default(),
        };
        let sig = Signature::test_signature();
        let tx_signed = tx.into_signed(sig);
        let envelope: ScrollTxEnvelope = tx_signed.into();
        let encoded = envelope.encoded_2718();
        let mut slice = encoded.as_slice();
        let decoded = ScrollTxEnvelope::decode_2718(&mut slice).unwrap();
        assert!(matches!(decoded, ScrollTxEnvelope::Eip1559(_)));
    }
}
