use alloy_consensus::{
    Eip658Value, Eip2718EncodableReceipt, FrameReceiptEnvelope, Receipt, ReceiptWithBloom,
    RlpDecodableReceipt, RlpEncodableReceipt, TxReceipt, Typed2718,
    proofs::ordered_trie_root_with_encoder,
};
use alloy_eips::{
    Decodable2718,
    eip2718::{Eip2718Result, Encodable2718},
};
use alloy_primitives::{B256, Bloom, Log, U256};
use alloy_rlp::{BufMut, Decodable, Encodable, Header};
use dogeos_protocol_types::{ScrollTransactionReceipt, ScrollTxType};
use reth_primitives_traits::InMemorySize;

/// Typed ethereum transaction receipt.
/// Receipt containing result of transaction execution.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub enum ScrollReceipt {
    /// Legacy receipt
    Legacy(ScrollTransactionReceipt),
    /// EIP-2930 receipt
    Eip2930(ScrollTransactionReceipt),
    /// EIP-1559 receipt
    Eip1559(ScrollTransactionReceipt),
    /// EIP-7702 receipt
    Eip7702(ScrollTransactionReceipt),
    /// L1 message receipt
    L1Message(Receipt),
    /// EIP-8141 frame receipt and non-consensus DA fee metadata.
    Eip8141 {
        receipt: FrameReceiptEnvelope,
        l1_fee: U256,
    },
}

impl ScrollReceipt {
    /// Returns [`ScrollTxType`] of the receipt.
    pub const fn tx_type(&self) -> ScrollTxType {
        match self {
            Self::Legacy(_) => ScrollTxType::Legacy,
            Self::Eip2930(_) => ScrollTxType::Eip2930,
            Self::Eip1559(_) => ScrollTxType::Eip1559,
            Self::Eip7702(_) => ScrollTxType::Eip7702,
            Self::Eip8141 { .. } => ScrollTxType::Eip8141,
            Self::L1Message(_) => ScrollTxType::L1Message,
        }
    }

    /// Returns inner [`Receipt`],
    pub const fn as_receipt(&self) -> Option<&Receipt> {
        match self {
            Self::Legacy(receipt)
            | Self::Eip2930(receipt)
            | Self::Eip1559(receipt)
            | Self::Eip7702(receipt) => Some(&receipt.inner),
            Self::L1Message(receipt) => Some(receipt),
            Self::Eip8141 { .. } => None,
        }
    }

    /// Returns length of RLP-encoded receipt fields with the given [`Bloom`] without an RLP header.
    pub fn rlp_encoded_fields_length(&self, bloom: &Bloom) -> usize {
        match self {
            Self::Legacy(receipt)
            | Self::Eip2930(receipt)
            | Self::Eip1559(receipt)
            | Self::Eip7702(receipt) => receipt.rlp_encoded_fields_length_with_bloom(bloom),
            Self::L1Message(receipt) => receipt.rlp_encoded_fields_length_with_bloom(bloom),
            Self::Eip8141 { receipt, .. } => {
                receipt.payload().cumulative_gas_used.length()
                    + receipt.payload().payer.length()
                    + receipt.payload().frame_receipts.length()
            }
        }
    }

    /// RLP-encodes receipt fields with the given [`Bloom`] without an RLP header.
    pub fn rlp_encode_fields(&self, bloom: &Bloom, out: &mut dyn BufMut) {
        match self {
            Self::Legacy(receipt)
            | Self::Eip2930(receipt)
            | Self::Eip1559(receipt)
            | Self::Eip7702(receipt) => receipt.rlp_encode_fields_with_bloom(bloom, out),
            Self::L1Message(receipt) => receipt.rlp_encode_fields_with_bloom(bloom, out),
            Self::Eip8141 { receipt, .. } => {
                receipt.payload().cumulative_gas_used.encode(out);
                receipt.payload().payer.encode(out);
                receipt.payload().frame_receipts.encode(out);
            }
        }
    }

    /// Returns RLP header for inner encoding.
    pub fn rlp_header_inner(&self, bloom: &Bloom) -> Header {
        if let Self::Eip8141 { receipt, .. } = self {
            return Header {
                list: true,
                payload_length: receipt.payload().cumulative_gas_used.length()
                    + receipt.payload().payer.length()
                    + receipt.payload().frame_receipts.length(),
            };
        }
        Header {
            list: true,
            payload_length: self.rlp_encoded_fields_length(bloom),
        }
    }

    /// Returns RLP header for inner encoding without bloom.
    pub fn rlp_header_inner_without_bloom(&self) -> Header {
        if matches!(self, Self::Eip8141 { .. }) {
            return self.rlp_header_inner(&Bloom::ZERO);
        }
        Header {
            list: true,
            payload_length: self.rlp_encoded_fields_length_without_bloom(),
        }
    }

    /// RLP-decodes the receipt from the provided buffer. This does not expect a type byte or
    /// network header.
    pub fn rlp_decode_inner(
        buf: &mut &[u8],
        tx_type: ScrollTxType,
    ) -> alloy_rlp::Result<ReceiptWithBloom<Self>> {
        if tx_type == ScrollTxType::Eip8141 {
            let receipt = FrameReceiptEnvelope::decode(buf)?;
            let logs_bloom = receipt.bloom();
            return Ok(ReceiptWithBloom {
                receipt: Self::Eip8141 {
                    receipt,
                    l1_fee: U256::ZERO,
                },
                logs_bloom,
            });
        }
        match tx_type {
            ScrollTxType::Legacy => {
                let ReceiptWithBloom {
                    receipt,
                    logs_bloom,
                } = RlpDecodableReceipt::rlp_decode_with_bloom(buf)?;
                Ok(ReceiptWithBloom {
                    receipt: Self::Legacy(receipt),
                    logs_bloom,
                })
            }
            ScrollTxType::Eip2930 => {
                let ReceiptWithBloom {
                    receipt,
                    logs_bloom,
                } = RlpDecodableReceipt::rlp_decode_with_bloom(buf)?;
                Ok(ReceiptWithBloom {
                    receipt: Self::Eip2930(receipt),
                    logs_bloom,
                })
            }
            ScrollTxType::Eip1559 => {
                let ReceiptWithBloom {
                    receipt,
                    logs_bloom,
                } = RlpDecodableReceipt::rlp_decode_with_bloom(buf)?;
                Ok(ReceiptWithBloom {
                    receipt: Self::Eip1559(receipt),
                    logs_bloom,
                })
            }
            ScrollTxType::Eip7702 => {
                let ReceiptWithBloom {
                    receipt,
                    logs_bloom,
                } = RlpDecodableReceipt::rlp_decode_with_bloom(buf)?;
                Ok(ReceiptWithBloom {
                    receipt: Self::Eip7702(receipt),
                    logs_bloom,
                })
            }
            ScrollTxType::Eip8141 => unreachable!("handled above"),
            ScrollTxType::L1Message => {
                let ReceiptWithBloom {
                    receipt,
                    logs_bloom,
                } = RlpDecodableReceipt::rlp_decode_with_bloom(buf)?;
                Ok(ReceiptWithBloom {
                    receipt: Self::L1Message(receipt),
                    logs_bloom,
                })
            }
        }
    }

    /// RLP-encodes receipt fields without an RLP header.
    pub fn rlp_encode_fields_without_bloom(&self, out: &mut dyn BufMut) {
        match self {
            Self::Eip8141 { .. } => self.rlp_encode_fields(&Bloom::ZERO, out),
            Self::Legacy(receipt)
            | Self::Eip2930(receipt)
            | Self::Eip1559(receipt)
            | Self::Eip7702(receipt) => {
                receipt.inner.status.encode(out);
                receipt.inner.cumulative_gas_used.encode(out);
                receipt.inner.logs.encode(out);
            }
            Self::L1Message(receipt) => {
                receipt.status.encode(out);
                receipt.cumulative_gas_used.encode(out);
                receipt.logs.encode(out);
            }
        }
    }

    /// Returns length of RLP-encoded receipt fields without an RLP header.
    pub fn rlp_encoded_fields_length_without_bloom(&self) -> usize {
        match self {
            Self::Eip8141 { .. } => self.rlp_encoded_fields_length(&Bloom::ZERO),
            Self::Legacy(receipt)
            | Self::Eip2930(receipt)
            | Self::Eip1559(receipt)
            | Self::Eip7702(receipt) => {
                receipt.inner.status.length()
                    + receipt.inner.cumulative_gas_used.length()
                    + receipt.inner.logs.length()
            }
            Self::L1Message(receipt) => {
                receipt.status.length()
                    + receipt.cumulative_gas_used.length()
                    + receipt.logs.length()
            }
        }
    }

    /// RLP-decodes the receipt from the provided buffer without bloom.
    pub fn rlp_decode_inner_without_bloom(
        buf: &mut &[u8],
        tx_type: ScrollTxType,
    ) -> alloy_rlp::Result<Self> {
        if tx_type == ScrollTxType::Eip8141 {
            return Ok(Self::Eip8141 {
                receipt: FrameReceiptEnvelope::decode(buf)?,
                l1_fee: U256::ZERO,
            });
        }
        let header = Header::decode(buf)?;
        if !header.list {
            return Err(alloy_rlp::Error::UnexpectedString);
        }

        let remaining = buf.len();
        let status = Decodable::decode(buf)?;
        let cumulative_gas_used = Decodable::decode(buf)?;
        let logs = Decodable::decode(buf)?;

        if buf.len() + header.payload_length != remaining {
            return Err(alloy_rlp::Error::UnexpectedLength);
        }

        let inner = Receipt {
            status,
            cumulative_gas_used,
            logs,
        };

        match tx_type {
            ScrollTxType::Legacy => Ok(Self::Legacy(ScrollTransactionReceipt {
                inner,
                l1_fee: Default::default(),
            })),
            ScrollTxType::Eip2930 => Ok(Self::Eip2930(ScrollTransactionReceipt {
                inner,
                l1_fee: Default::default(),
            })),
            ScrollTxType::Eip1559 => Ok(Self::Eip1559(ScrollTransactionReceipt {
                inner,
                l1_fee: Default::default(),
            })),
            ScrollTxType::Eip8141 => unreachable!("handled above"),
            ScrollTxType::Eip7702 => Ok(Self::Eip7702(ScrollTransactionReceipt {
                inner,
                l1_fee: Default::default(),
            })),
            ScrollTxType::L1Message => Ok(Self::L1Message(inner)),
        }
    }

    /// Returns the l1 fee for the transaction receipt.
    pub const fn l1_fee(&self) -> U256 {
        match self {
            Self::Legacy(receipt)
            | Self::Eip2930(receipt)
            | Self::Eip1559(receipt)
            | Self::Eip7702(receipt) => receipt.l1_fee,
            Self::L1Message(_) => U256::ZERO,
            Self::Eip8141 { l1_fee, .. } => *l1_fee,
        }
    }

    /// Calculates the receipt root for a header for the reference type of [Receipt].
    ///
    /// NOTE: Prefer `proofs::calculate_receipt_root` if you have log blooms memoized.
    pub fn calculate_receipt_root_no_memo(receipts: &[Self]) -> B256 {
        ordered_trie_root_with_encoder(receipts, |r, buf| r.with_bloom_ref().encode_2718(buf))
    }
}

impl Eip2718EncodableReceipt for ScrollReceipt {
    fn eip2718_encoded_length_with_bloom(&self, bloom: &Bloom) -> usize {
        !self.tx_type().is_legacy() as usize + self.rlp_header_inner(bloom).length_with_payload()
    }

    fn eip2718_encode_with_bloom(&self, bloom: &Bloom, out: &mut dyn BufMut) {
        if !self.tx_type().is_legacy() {
            out.put_u8(self.tx_type() as u8);
        }
        self.rlp_header_inner(bloom).encode(out);
        self.rlp_encode_fields(bloom, out);
    }
}

impl RlpEncodableReceipt for ScrollReceipt {
    fn rlp_encoded_length_with_bloom(&self, bloom: &Bloom) -> usize {
        let mut len = self.eip2718_encoded_length_with_bloom(bloom);
        if !self.tx_type().is_legacy() {
            len += Header {
                list: false,
                payload_length: self.eip2718_encoded_length_with_bloom(bloom),
            }
            .length();
        }

        len
    }

    fn rlp_encode_with_bloom(&self, bloom: &Bloom, out: &mut dyn BufMut) {
        if !self.tx_type().is_legacy() {
            Header {
                list: false,
                payload_length: self.eip2718_encoded_length_with_bloom(bloom),
            }
            .encode(out);
        }
        self.eip2718_encode_with_bloom(bloom, out);
    }
}

impl RlpDecodableReceipt for ScrollReceipt {
    fn rlp_decode_with_bloom(buf: &mut &[u8]) -> alloy_rlp::Result<ReceiptWithBloom<Self>> {
        let header_buf = &mut &**buf;
        let header = Header::decode(header_buf)?;

        // Legacy receipt, reuse initial buffer without advancing
        if header.list {
            return Self::rlp_decode_inner(buf, ScrollTxType::Legacy);
        }

        // Otherwise, advance the buffer and try decoding type flag followed by receipt
        *buf = *header_buf;

        let remaining = buf.len();
        let tx_type = ScrollTxType::decode(buf)?;
        let this = Self::rlp_decode_inner(buf, tx_type)?;

        if buf.len() + header.payload_length != remaining {
            return Err(alloy_rlp::Error::UnexpectedLength);
        }

        Ok(this)
    }
}

impl Encodable2718 for ScrollReceipt {
    fn encode_2718_len(&self) -> usize {
        !self.tx_type().is_legacy() as usize
            + self.rlp_header_inner_without_bloom().length_with_payload()
    }

    fn encode_2718(&self, out: &mut dyn BufMut) {
        if !self.tx_type().is_legacy() {
            out.put_u8(self.tx_type() as u8);
        }
        self.rlp_header_inner_without_bloom().encode(out);
        self.rlp_encode_fields_without_bloom(out);
    }
}

impl Decodable2718 for ScrollReceipt {
    fn typed_decode(ty: u8, buf: &mut &[u8]) -> Eip2718Result<Self> {
        Ok(Self::rlp_decode_inner_without_bloom(
            buf,
            ScrollTxType::try_from(ty)?,
        )?)
    }

    fn fallback_decode(buf: &mut &[u8]) -> Eip2718Result<Self> {
        Ok(Self::rlp_decode_inner_without_bloom(
            buf,
            ScrollTxType::Legacy,
        )?)
    }
}

impl Encodable for ScrollReceipt {
    fn encode(&self, out: &mut dyn BufMut) {
        self.network_encode(out);
    }

    fn length(&self) -> usize {
        self.network_len()
    }
}

impl Decodable for ScrollReceipt {
    fn decode(buf: &mut &[u8]) -> alloy_rlp::Result<Self> {
        Ok(Self::network_decode(buf)?)
    }
}

impl TxReceipt for ScrollReceipt {
    type Log = Log;

    fn status_or_post_state(&self) -> Eip658Value {
        match self {
            Self::Eip8141 { receipt, .. } => receipt.status_or_post_state(),
            _ => self.as_receipt().unwrap().status_or_post_state(),
        }
    }

    fn status(&self) -> bool {
        match self {
            Self::Eip8141 { receipt, .. } => receipt.status(),
            _ => self.as_receipt().unwrap().status(),
        }
    }

    fn bloom(&self) -> Bloom {
        match self {
            Self::Eip8141 { receipt, .. } => receipt.bloom(),
            _ => self.as_receipt().unwrap().bloom(),
        }
    }

    fn cumulative_gas_used(&self) -> u64 {
        match self {
            Self::Eip8141 { receipt, .. } => receipt.cumulative_gas_used(),
            _ => self.as_receipt().unwrap().cumulative_gas_used(),
        }
    }

    fn logs(&self) -> &[Log] {
        match self {
            Self::Eip8141 { receipt, .. } => receipt.logs(),
            _ => self.as_receipt().unwrap().logs(),
        }
    }
}

impl Typed2718 for ScrollReceipt {
    fn ty(&self) -> u8 {
        self.tx_type().into()
    }
}

impl InMemorySize for ScrollReceipt {
    fn size(&self) -> usize {
        match self {
            Self::Eip8141 { receipt, .. } => receipt.length(),
            _ => self.as_receipt().unwrap().size(),
        }
    }
}

#[cfg(feature = "reth-codec")]
mod compact {
    use super::*;
    use alloy_primitives::U256;
    use reth_codecs::Compact;
    use std::borrow::Cow;

    /// Makes the Scroll transaction type visible to the upstream compact derive as a
    /// fixed-width transaction-type field. The old Scroll fork taught the derive macro
    /// about `ScrollTxType` directly; delegating through this private wrapper preserves
    /// that encoding without carrying a fork of the proc-macro crate.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct OpTxType(ScrollTxType);

    impl Compact for OpTxType {
        fn to_compact<B>(&self, buf: &mut B) -> usize
        where
            B: bytes::BufMut + AsMut<[u8]>,
        {
            self.0.to_compact(buf)
        }

        fn from_compact(buf: &[u8], len: usize) -> (Self, &[u8]) {
            let (tx_type, remaining) = ScrollTxType::from_compact(buf, len);
            (Self(tx_type), remaining)
        }
    }

    #[derive(reth_codecs::CompactZstd)]
    #[reth_zstd(
        compressor = reth_zstd_compressors::with_receipt_compressor,
        decompressor = reth_zstd_compressors::with_receipt_decompressor
    )]
    struct CompactScrollReceipt<'a> {
        tx_type: OpTxType,
        success: bool,
        cumulative_gas_used: u64,
        #[allow(clippy::owned_cow)]
        logs: Cow<'a, Vec<Log>>,
        l1_fee: Option<U256>,
    }

    impl<'a> From<&'a ScrollReceipt> for CompactScrollReceipt<'a> {
        fn from(receipt: &'a ScrollReceipt) -> Self {
            Self {
                tx_type: OpTxType(receipt.tx_type()),
                success: receipt.status(),
                cumulative_gas_used: receipt.cumulative_gas_used(),
                logs: Cow::Borrowed(&receipt.as_receipt().expect("standard receipt").logs),
                l1_fee: (receipt.l1_fee() != U256::ZERO).then_some(receipt.l1_fee()),
            }
        }
    }

    impl From<CompactScrollReceipt<'_>> for ScrollReceipt {
        fn from(receipt: CompactScrollReceipt<'_>) -> Self {
            let CompactScrollReceipt {
                tx_type,
                success,
                cumulative_gas_used,
                logs,
                l1_fee,
            } = receipt;

            let inner = Receipt {
                status: success.into(),
                cumulative_gas_used,
                logs: logs.into_owned(),
            };

            match tx_type.0 {
                ScrollTxType::Legacy => Self::Legacy(ScrollTransactionReceipt::new(
                    inner,
                    l1_fee.unwrap_or_default(),
                )),
                ScrollTxType::Eip2930 => Self::Eip2930(ScrollTransactionReceipt::new(
                    inner,
                    l1_fee.unwrap_or_default(),
                )),
                ScrollTxType::Eip1559 => Self::Eip1559(ScrollTransactionReceipt::new(
                    inner,
                    l1_fee.unwrap_or_default(),
                )),
                ScrollTxType::Eip7702 => Self::Eip7702(ScrollTransactionReceipt::new(
                    inner,
                    l1_fee.unwrap_or_default(),
                )),
                ScrollTxType::Eip8141 => panic!("frame receipt uses its own compact encoding"),
                ScrollTxType::L1Message => Self::L1Message(inner),
            }
        }
    }

    impl Compact for ScrollReceipt {
        fn to_compact<B>(&self, buf: &mut B) -> usize
        where
            B: bytes::BufMut + AsMut<[u8]>,
        {
            if let Self::Eip8141 { receipt, l1_fee } = self {
                // 0xff is reserved outside the standard compact flags, matching upstream.
                let start = buf.as_mut().len();
                buf.put_u8(0xff);
                l1_fee.encode(buf);
                receipt.encode(buf);
                return buf.as_mut().len() - start;
            }
            CompactScrollReceipt::from(self).to_compact(buf)
        }

        fn from_compact(buf: &[u8], len: usize) -> (Self, &[u8]) {
            if buf.first() == Some(&0xff) {
                let mut encoded = &buf[1..len];
                let l1_fee = U256::decode(&mut encoded).expect("invalid frame DA fee");
                let receipt =
                    FrameReceiptEnvelope::decode(&mut encoded).expect("invalid frame receipt");
                assert!(encoded.is_empty(), "trailing compact frame receipt bytes");
                return (Self::Eip8141 { receipt, l1_fee }, &buf[len..]);
            }
            let (receipt, buf) = CompactScrollReceipt::from_compact(buf, len);
            (receipt.into(), buf)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn frame_receipt_encoding_matches_upstream_and_preserves_da_metadata() {
            use alloy_eips::eip8141::{FrameReceipt, FrameReceiptPayload, FrameStatus};
            let frame: FrameReceiptEnvelope = FrameReceiptPayload {
                cumulative_gas_used: 123_456,
                payer: alloy_primitives::Address::repeat_byte(0xb0),
                frame_receipts: vec![FrameReceipt {
                    status: FrameStatus::Success,
                    ..Default::default()
                }],
            }
            .into();
            let receipt = ScrollReceipt::Eip8141 {
                receipt: frame.clone(),
                l1_fee: U256::from(77),
            };
            let mut encoded = vec![];
            receipt.encode_2718(&mut encoded);
            let upstream = alloy_consensus::ReceiptEnvelope::Eip8141(frame);
            assert_eq!(encoded, upstream.encoded_2718());
            let decoded = ScrollReceipt::decode_2718(&mut encoded.as_slice()).unwrap();
            assert_eq!(decoded.cumulative_gas_used(), receipt.cumulative_gas_used());
            assert_eq!(decoded.l1_fee(), U256::ZERO);
            let mut stored = vec![];
            let len = receipt.to_compact(&mut stored);
            let (restored, rest) = ScrollReceipt::from_compact(&stored, len);
            assert!(rest.is_empty());
            assert_eq!(restored, receipt);
        }

        #[test]
        fn compact_receipt_roundtrip_for_every_transaction_type() {
            for tx_type in ScrollTxType::ALL {
                let receipt = match tx_type {
                    ScrollTxType::Legacy => ScrollReceipt::Legacy(Default::default()),
                    ScrollTxType::Eip2930 => ScrollReceipt::Eip2930(Default::default()),
                    ScrollTxType::Eip1559 => ScrollReceipt::Eip1559(Default::default()),
                    ScrollTxType::Eip7702 => ScrollReceipt::Eip7702(Default::default()),
                    ScrollTxType::Eip8141 => ScrollReceipt::Eip8141 {
                        receipt: alloy_eips::eip8141::FrameReceiptPayload::default().into(),
                        l1_fee: U256::ZERO,
                    },
                    ScrollTxType::L1Message => ScrollReceipt::L1Message(Default::default()),
                };

                let mut encoded = Vec::new();
                let len = receipt.to_compact(&mut encoded);
                let (decoded, remaining) = ScrollReceipt::from_compact(&encoded, len);

                assert_eq!(decoded, receipt, "failed for {tx_type:?}");
                assert!(remaining.is_empty(), "left bytes for {tx_type:?}");
            }
        }
    }
}

#[cfg(feature = "reth-codec")]
reth_codecs::impl_compression_for_compact!(ScrollReceipt);
