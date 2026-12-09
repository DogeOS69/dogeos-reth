use alloc::vec::Vec;
use alloy_primitives::{Address, B256, Bytes, U256, keccak256};
use alloy_rlp::Encodable;
use alloy_rpc_types_engine::{PayloadAttributes, PayloadId};
use reth_payload_primitives::PayloadAttributes as PayloadAttributesTrait;

/// DogeOS rollup payloads use the Scroll Engine V1 payload-ID domain.
const DOGEOS_PAYLOAD_VERSION: u8 = 1;

/// Engine payload attributes with forced transactions and `noTxPool` support.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrollPayloadAttributes {
    pub payload_attributes: PayloadAttributes,
    pub transactions: Option<Vec<Bytes>>,
    pub no_tx_pool: bool,
    pub block_data_hint: BlockDataHint,
    pub gas_limit: Option<u64>,
    /// Omit the executed-block cache entry for a finalized payload with no transactions.
    /// The complete block is still returned to the Engine caller.
    #[serde(default, skip_serializing_if = "core::ops::Not::not")]
    pub skip_empty_block_preinsertion: bool,
}

/// Legacy pre-Euclid block fields retained in the Engine JSON and payload-ID contract.
///
/// The Feynman+/post-Euclid payload builder intentionally ignores these values: execution owns the
/// state root and consensus fixes coinbase, nonce, difficulty, and extra data.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockDataHint {
    pub extra_data: Option<Bytes>,
    pub state_root: Option<B256>,
    pub coinbase: Option<Address>,
    pub nonce: Option<u64>,
    pub difficulty: Option<U256>,
}

impl BlockDataHint {
    pub const fn is_empty(&self) -> bool {
        self.extra_data.is_none()
            && self.state_root.is_none()
            && self.coinbase.is_none()
            && self.nonce.is_none()
            && self.difficulty.is_none()
    }
}

impl PayloadAttributesTrait for ScrollPayloadAttributes {
    fn payload_id(&self, parent_hash: &B256) -> PayloadId {
        payload_id_scroll(parent_hash, self)
    }

    fn timestamp(&self) -> u64 {
        self.payload_attributes.timestamp
    }

    fn slot_number(&self) -> Option<u64> {
        // DogeOS does not use Ethereum slot-number payload fields.
        None
    }

    fn withdrawals(&self) -> Option<&Vec<alloy_eips::eip4895::Withdrawal>> {
        self.payload_attributes.withdrawals.as_ref()
    }

    fn parent_beacon_block_root(&self) -> Option<B256> {
        self.payload_attributes.parent_beacon_block_root
    }
}

/// Generates a stable payload identifier over every DogeOS-specific input.
pub fn payload_id_scroll(parent: &B256, attributes: &ScrollPayloadAttributes) -> PayloadId {
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    hasher.update(parent.as_slice());
    hasher.update(attributes.payload_attributes.timestamp.to_be_bytes());
    hasher.update(attributes.payload_attributes.prev_randao.as_slice());
    hasher.update(
        attributes
            .payload_attributes
            .suggested_fee_recipient
            .as_slice(),
    );
    if let Some(withdrawals) = &attributes.payload_attributes.withdrawals {
        let mut encoded = Vec::new();
        withdrawals.encode(&mut encoded);
        hasher.update(encoded);
    }
    if let Some(root) = attributes.payload_attributes.parent_beacon_block_root {
        hasher.update(root);
    }
    if attributes.no_tx_pool
        || attributes
            .transactions
            .as_ref()
            .is_some_and(|txs| !txs.is_empty())
    {
        hasher.update([attributes.no_tx_pool as u8]);
        hasher.update(
            attributes
                .transactions
                .as_ref()
                .map_or(0, Vec::len)
                .to_be_bytes(),
        );
        if let Some(transactions) = &attributes.transactions {
            for transaction in transactions {
                hasher.update(keccak256(transaction));
            }
        }
    }
    if let Some(value) = &attributes.block_data_hint.extra_data {
        hasher.update(value);
    }
    if let Some(value) = attributes.block_data_hint.state_root {
        hasher.update(value);
    }
    if let Some(value) = attributes.block_data_hint.coinbase {
        hasher.update(value);
    }
    if let Some(value) = attributes.block_data_hint.nonce {
        hasher.update(value.to_be_bytes());
    }
    if let Some(value) = attributes.block_data_hint.difficulty {
        hasher.update(value.to_be_bytes::<32>());
    }
    if let Some(value) = attributes.gas_limit {
        hasher.update(value.to_be_bytes());
    }

    let mut output = hasher.finalize();
    if attributes.skip_empty_block_preinsertion {
        // Wrap the full legacy digest in a separate domain. A suffix on the legacy preimage
        // could be absorbed by variable-length fields such as block_data_hint.extra_data.
        let mut opt_in_hasher = sha2::Sha256::new();
        opt_in_hasher.update(b"dogeos/payload-id/skip-empty-block-preinsertion/v1\0");
        opt_in_hasher.update(output);
        output = opt_in_hasher.finalize();
    }
    // Reth 2 computes the ID directly from RPC attributes and no longer passes the Engine method
    // version into a builder-attributes constructor. DogeOS only supports Scroll Engine V1, so
    // retain the oracle's version-domain byte explicitly.
    output[0] = DOGEOS_PAYLOAD_VERSION;
    PayloadId::new(
        output[..8]
            .try_into()
            .expect("SHA-256 output has at least eight bytes"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_fields_change_payload_id() {
        let parent = B256::repeat_byte(1);
        let base = ScrollPayloadAttributes::default();
        assert_eq!(
            base.payload_id(&parent),
            PayloadId::new([0x01, 0xd8, 0x90, 0x28, 0xac, 0x91, 0x1a, 0x64])
        );
        let mut changed = base.clone();
        changed.no_tx_pool = true;
        assert_ne!(base.payload_id(&parent), changed.payload_id(&parent));

        changed = base.clone();
        changed.block_data_hint = BlockDataHint {
            extra_data: Some(Bytes::from_static(b"legacy")),
            state_root: Some(B256::repeat_byte(2)),
            coinbase: Some(Address::repeat_byte(3)),
            nonce: Some(4),
            difficulty: Some(U256::from(5)),
        };
        assert_ne!(base.payload_id(&parent), changed.payload_id(&parent));
    }

    #[test]
    fn payload_id_matches_the_legacy_scroll_v1_vector() {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Fixture {
            parent_hash: B256,
            attributes: ScrollPayloadAttributes,
            expected_payload_id: PayloadId,
        }

        let fixture: Fixture = serde_json::from_str(include_str!(
            "../../../fixtures/engine-v1/payload-id-scroll-v1.json"
        ))
        .unwrap();

        assert_eq!(
            payload_id_scroll(&fixture.parent_hash, &fixture.attributes),
            fixture.expected_payload_id
        );
        assert!(!fixture.attributes.skip_empty_block_preinsertion);
        let mut json = serde_json::to_value(&fixture.attributes).unwrap();
        json["skipEmptyBlockPreinsertion"] = false.into();
        let explicit_false: ScrollPayloadAttributes = serde_json::from_value(json).unwrap();
        assert_eq!(
            explicit_false.payload_id(&fixture.parent_hash),
            fixture.expected_payload_id
        );
        let opted_in = ScrollPayloadAttributes {
            skip_empty_block_preinsertion: true,
            ..explicit_false
        };
        assert_ne!(
            opted_in.payload_id(&fixture.parent_hash),
            fixture.expected_payload_id
        );
    }

    #[test]
    fn skip_empty_block_preinsertion_wire_defaults_and_roundtrip() {
        let base = ScrollPayloadAttributes::default();
        let mut json = serde_json::to_value(&base).unwrap();
        assert!(json.get("skipEmptyBlockPreinsertion").is_none());
        assert_eq!(
            serde_json::from_value::<ScrollPayloadAttributes>(json.clone()).unwrap(),
            base
        );
        for enabled in [false, true] {
            json["skipEmptyBlockPreinsertion"] = enabled.into();
            let decoded: ScrollPayloadAttributes = serde_json::from_value(json.clone()).unwrap();
            assert_eq!(decoded.skip_empty_block_preinsertion, enabled);
            let encoded = serde_json::to_value(&decoded).unwrap();
            assert_eq!(
                encoded.get("skipEmptyBlockPreinsertion"),
                enabled.then_some(&serde_json::Value::Bool(true))
            );
            assert_eq!(
                serde_json::from_value::<ScrollPayloadAttributes>(encoded).unwrap(),
                decoded
            );
        }
    }

    #[test]
    fn attributes_roundtrip_json() {
        let attributes = ScrollPayloadAttributes {
            no_tx_pool: true,
            gas_limit: Some(10_000_000),
            ..Default::default()
        };
        let json = serde_json::to_string(&attributes).unwrap();
        assert!(json.contains("\"payloadAttributes\""));
        assert!(json.contains("\"noTxPool\":true"));
        assert_eq!(
            serde_json::from_str::<ScrollPayloadAttributes>(&json).unwrap(),
            attributes
        );
    }
}
