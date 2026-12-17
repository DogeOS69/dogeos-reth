//! Consensus checks owned by the standalone Feynman+ DogeOS node.

use alloy_consensus::{
    BlockHeader as _, EMPTY_OMMER_ROOT_HASH, TxReceipt, proofs::calculate_receipt_root,
};
use alloy_primitives::{Address, B64, B256, Bloom, U256};
use dogeos_protocol_types::ScrollTransaction;
use dogeos_reth_primitives::{DogeosBlock, DogeosPrimitives, ScrollReceipt};
use reth_consensus::{Consensus, ConsensusError, FullConsensus, HeaderValidator, ReceiptRootBloom};
use reth_consensus_common::validation::{
    validate_against_parent_hash_number, validate_body_against_header, validate_header_gas,
};
use reth_execution_types::BlockExecutionResult;
use reth_primitives_traits::{
    BlockBody as _, GotExpected, RecoveredBlock, SealedBlock, SealedHeader,
    constants::{GAS_LIMIT_BOUND_DIVISOR, MINIMUM_GAS_LIMIT},
    receipt::gas_spent_by_transactions,
};

pub use dogeos_protocol_types::MAX_L2_BASE_FEE as DOGEOS_MAXIMUM_BASE_FEE;
pub const DOGEOS_BLOCK_DIFFICULTY: U256 = U256::from_limbs([1, 0, 0, 0]);

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum DogeosConsensusError {
    #[error("invalid L1 message order")]
    InvalidL1MessageOrder,
    #[error("block mix hash is not zero: {0:?}")]
    MixHashNotZero(Option<B256>),
    #[error("block coinbase is not zero: {0}")]
    CoinbaseNotZero(Address),
    #[error("block nonce is not zero: {0:?}")]
    NonceNotZero(Option<B64>),
    #[error("block difficulty must be one: {0}")]
    DifficultyNotOne(U256),
    #[error("block extra data must be empty")]
    ExtraDataNotEmpty,
    #[error("base fee missing")]
    BaseFeeMissing,
    #[error("base fee exceeds {DOGEOS_MAXIMUM_BASE_FEE}")]
    BaseFeeOverLimit,
    #[error("withdrawals are not supported")]
    WithdrawalsPresent,
    #[error("blob fields are not supported")]
    BlobFieldsPresent,
}

impl From<DogeosConsensusError> for ConsensusError {
    fn from(value: DogeosConsensusError) -> Self {
        Self::other(value)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DogeosConsensus;

impl FullConsensus<DogeosPrimitives> for DogeosConsensus {
    fn validate_block_post_execution(
        &self,
        block: &RecoveredBlock<DogeosBlock>,
        result: &BlockExecutionResult<ScrollReceipt>,
        receipt_root_bloom: Option<ReceiptRootBloom>,
        _block_access_list_hash: Option<B256>,
    ) -> Result<(), ConsensusError> {
        let cumulative_gas_used = result
            .receipts
            .last()
            .map(TxReceipt::cumulative_gas_used)
            .unwrap_or_default();
        if block.gas_used() != cumulative_gas_used {
            return Err(ConsensusError::BlockGasUsed {
                gas: GotExpected {
                    got: cumulative_gas_used,
                    expected: block.gas_used(),
                },
                gas_spent_by_tx: gas_spent_by_transactions(&result.receipts),
            });
        }

        let (receipts_root, logs_bloom) = if let Some(value) = receipt_root_bloom {
            value
        } else {
            let receipts = result
                .receipts
                .iter()
                .map(TxReceipt::with_bloom_ref)
                .collect::<Vec<_>>();
            let root = calculate_receipt_root(&receipts);
            let bloom = receipts
                .iter()
                .fold(Bloom::ZERO, |bloom, receipt| bloom | receipt.bloom_ref());
            (root, bloom)
        };
        if receipts_root != block.receipts_root() {
            return Err(ConsensusError::BodyReceiptRootDiff(
                GotExpected {
                    got: receipts_root,
                    expected: block.receipts_root(),
                }
                .into(),
            ));
        }
        if logs_bloom != block.logs_bloom() {
            return Err(ConsensusError::BodyBloomLogDiff(
                GotExpected {
                    got: logs_bloom,
                    expected: block.logs_bloom(),
                }
                .into(),
            ));
        }
        Ok(())
    }
}

impl Consensus<DogeosBlock> for DogeosConsensus {
    fn validate_body_against_header(
        &self,
        body: &<DogeosBlock as reth_primitives_traits::Block>::Body,
        header: &SealedHeader<alloy_consensus::Header>,
    ) -> Result<(), ConsensusError> {
        validate_body_against_header(body, header.header())
    }

    fn validate_block_pre_execution(
        &self,
        block: &SealedBlock<DogeosBlock>,
    ) -> Result<(), ConsensusError> {
        if block
            .body()
            .ommers()
            .is_some_and(|ommers| !ommers.is_empty())
        {
            return Err(ConsensusError::msg("uncles not allowed"));
        }
        if block.ommers_hash() != EMPTY_OMMER_ROOT_HASH {
            return Err(ConsensusError::TheMergeOmmerRootIsNotEmpty);
        }
        block
            .ensure_transaction_root_valid()
            .map_err(|error| ConsensusError::BodyTransactionRootDiff(error.into()))?;
        if block.body().withdrawals().is_some() {
            return Err(DogeosConsensusError::WithdrawalsPresent.into());
        }
        validate_l1_messages(block.body().transactions())?;
        Ok(())
    }
}

impl DogeosConsensus {
    /// Supported deterministic header fields, without the host clock or parent/state checks.
    pub fn validate_header_shape(
        &self,
        header: &alloy_consensus::Header,
    ) -> Result<(), ConsensusError> {
        if header.ommers_hash() != EMPTY_OMMER_ROOT_HASH {
            return Err(ConsensusError::TheMergeOmmerRootIsNotEmpty);
        }
        if header.mix_hash() != Some(B256::ZERO) {
            return Err(DogeosConsensusError::MixHashNotZero(header.mix_hash()).into());
        }
        if header.beneficiary() != Address::ZERO {
            return Err(DogeosConsensusError::CoinbaseNotZero(header.beneficiary()).into());
        }
        if header.nonce() != Some(B64::ZERO) {
            return Err(DogeosConsensusError::NonceNotZero(header.nonce()).into());
        }
        if header.difficulty() != DOGEOS_BLOCK_DIFFICULTY {
            return Err(DogeosConsensusError::DifficultyNotOne(header.difficulty()).into());
        }
        if !header.extra_data().is_empty() {
            return Err(DogeosConsensusError::ExtraDataNotEmpty.into());
        }
        let Some(base_fee) = header.base_fee_per_gas() else {
            return Err(DogeosConsensusError::BaseFeeMissing.into());
        };
        if base_fee > DOGEOS_MAXIMUM_BASE_FEE {
            return Err(DogeosConsensusError::BaseFeeOverLimit.into());
        }
        if header.withdrawals_root().is_some()
            || header.blob_gas_used().is_some()
            || header.excess_blob_gas().is_some()
            || header.parent_beacon_block_root().is_some()
            || header.requests_hash().is_some()
            || header.block_access_list_hash().is_some()
            || header.slot_number().is_some()
        {
            return Err(DogeosConsensusError::BlobFieldsPresent.into());
        }
        Ok(())
    }
}

impl HeaderValidator<alloy_consensus::Header> for DogeosConsensus {
    fn validate_header(
        &self,
        header: &SealedHeader<alloy_consensus::Header>,
    ) -> Result<(), ConsensusError> {
        let header = header.header();
        self.validate_header_shape(header)?;
        // A proof guest has no wall clock. Future-block admission is a host check; all
        // deterministic header rules below and above also apply inside the guest.
        #[cfg(not(target_os = "zkvm"))]
        validate_header_timestamp(header)?;
        validate_header_gas(header)?;
        Ok(())
    }

    fn validate_header_against_parent(
        &self,
        header: &SealedHeader<alloy_consensus::Header>,
        parent: &SealedHeader<alloy_consensus::Header>,
    ) -> Result<(), ConsensusError> {
        validate_against_parent_hash_number(header.header(), parent)?;
        if header.timestamp() < parent.timestamp() {
            return Err(ConsensusError::TimestampIsInPast {
                parent_timestamp: parent.timestamp(),
                timestamp: header.timestamp(),
            });
        }
        validate_gas_limit_against_parent(header.gas_limit(), parent.gas_limit())
    }
}

#[cfg(not(target_os = "zkvm"))]
fn validate_header_timestamp(header: &alloy_consensus::Header) -> Result<(), ConsensusError> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock is after the Unix epoch")
        .as_secs();
    if header.timestamp() > now {
        return Err(ConsensusError::TimestampIsInPast {
            parent_timestamp: now,
            timestamp: header.timestamp(),
        });
    }
    Ok(())
}

pub fn validate_l1_messages<'a>(
    transactions: impl IntoIterator<Item = &'a dogeos_reth_primitives::ScrollTransactionSigned>,
) -> Result<(), DogeosConsensusError> {
    let mut saw_l2 = false;
    let mut next_queue_index = None;
    for transaction in transactions {
        if transaction.is_l1_message() {
            if saw_l2 {
                return Err(DogeosConsensusError::InvalidL1MessageOrder);
            }
            let queue_index = transaction
                .queue_index()
                .expect("L1 message has queue index");
            if next_queue_index.is_some_and(|expected| queue_index != expected) {
                return Err(DogeosConsensusError::InvalidL1MessageOrder);
            }
            next_queue_index = Some(queue_index + 1);
        } else {
            saw_l2 = true;
        }
    }
    Ok(())
}

/// Validate the gas-limit relationship using values authenticated by headers or proof inputs.
pub fn validate_gas_limit_against_parent(
    gas_limit: u64,
    parent_gas_limit: u64,
) -> Result<(), ConsensusError> {
    let diff = gas_limit.abs_diff(parent_gas_limit);
    let limit = parent_gas_limit / GAS_LIMIT_BOUND_DIVISOR;
    if diff > limit {
        return if gas_limit > parent_gas_limit {
            Err(ConsensusError::GasLimitInvalidIncrease {
                parent_gas_limit,
                child_gas_limit: gas_limit,
            })
        } else {
            Err(ConsensusError::GasLimitInvalidDecrease {
                parent_gas_limit,
                child_gas_limit: gas_limit,
            })
        };
    }
    if gas_limit < MINIMUM_GAS_LIMIT {
        return Err(ConsensusError::GasLimitInvalidMinimum {
            child_gas_limit: gas_limit,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_consensus::{Signed, TxEip1559};
    use alloy_primitives::Signature;
    use dogeos_protocol_types::TxL1Message;

    fn l2() -> dogeos_reth_primitives::ScrollTransactionSigned {
        Signed::new_unchecked(
            TxEip1559::default(),
            Signature::test_signature(),
            B256::ZERO,
        )
        .into()
    }

    fn l1(index: u64) -> dogeos_reth_primitives::ScrollTransactionSigned {
        TxL1Message {
            queue_index: index,
            ..Default::default()
        }
        .into()
    }

    fn valid_header() -> alloy_consensus::Header {
        alloy_consensus::Header {
            ommers_hash: EMPTY_OMMER_ROOT_HASH,
            beneficiary: Address::ZERO,
            difficulty: DOGEOS_BLOCK_DIFFICULTY,
            mix_hash: B256::ZERO,
            nonce: B64::ZERO,
            base_fee_per_gas: Some(1),
            gas_limit: 20_000_000,
            ..Default::default()
        }
    }

    #[test]
    fn l1_messages_must_be_a_sequential_prefix() {
        assert!(validate_l1_messages(&[l1(7), l1(8), l2()]).is_ok());
        assert_eq!(
            validate_l1_messages(&[l1(7), l1(9)]),
            Err(DogeosConsensusError::InvalidL1MessageOrder)
        );
        assert_eq!(
            validate_l1_messages(&[l2(), l1(7)]),
            Err(DogeosConsensusError::InvalidL1MessageOrder)
        );
    }

    #[test]
    fn equal_parent_timestamp_is_valid() {
        let parent = SealedHeader::seal_slow(alloy_consensus::Header {
            gas_limit: 20_000_000,
            timestamp: 10,
            ..Default::default()
        });
        let child = SealedHeader::seal_slow(alloy_consensus::Header {
            parent_hash: parent.hash(),
            number: 1,
            gas_limit: 20_000_000,
            timestamp: 10,
            ..Default::default()
        });
        assert!(
            DogeosConsensus
                .validate_header_against_parent(&child, &parent)
                .is_ok()
        );
    }

    #[test]
    fn post_euclid_header_fields_are_enforced() {
        let consensus = DogeosConsensus;
        assert!(
            consensus
                .validate_header(&SealedHeader::seal_slow(valid_header()))
                .is_ok()
        );

        let mut header = valid_header();
        header.difficulty = U256::from(2);
        assert!(matches!(
            consensus.validate_header(&SealedHeader::seal_slow(header)),
            Err(ConsensusError::Other(message)) if message.to_string().contains("difficulty must be one")
        ));

        let mut header = valid_header();
        header.beneficiary = Address::repeat_byte(1);
        assert!(matches!(
            consensus.validate_header(&SealedHeader::seal_slow(header)),
            Err(ConsensusError::Other(message)) if message.to_string().contains("coinbase is not zero")
        ));

        let mut header = valid_header();
        header.nonce = B64::repeat_byte(1);
        assert!(matches!(
            consensus.validate_header(&SealedHeader::seal_slow(header)),
            Err(ConsensusError::Other(message)) if message.to_string().contains("nonce is not zero")
        ));

        let mut header = valid_header();
        header.extra_data = alloy_primitives::Bytes::from_static(b"clique");
        assert!(matches!(
            consensus.validate_header(&SealedHeader::seal_slow(header)),
            Err(ConsensusError::Other(message)) if message.to_string().contains("extra data must be empty")
        ));
    }

    #[test]
    fn amsterdam_header_extensions_are_rejected() {
        // The old header decoder could not represent these fields. A dependency upgrade must
        // not make either extension valid, including an explicitly zero slot number.
        for (bal_hash, slot) in [
            (Some(B256::ZERO), None),
            (None, Some(0)),
            (Some(B256::repeat_byte(1)), Some(42)),
        ] {
            let mut header = valid_header();
            header.block_access_list_hash = bal_hash;
            header.slot_number = slot;
            assert!(matches!(
                DogeosConsensus.validate_header(&SealedHeader::seal_slow(header)),
                Err(ConsensusError::Other(error))
                    if error.downcast_ref::<DogeosConsensusError>() == Some(&DogeosConsensusError::BlobFieldsPresent)
            ));
        }
    }

    #[test]
    fn base_fee_over_the_420_000_gwei_cap_is_rejected() {
        assert_eq!(DOGEOS_MAXIMUM_BASE_FEE, 420_000_000_000_000);

        // Above the previous 10 gwei cap, e.g. the 420 gwei activation overhead.
        for base_fee in [10_000_000_001, 420_000_000_000, DOGEOS_MAXIMUM_BASE_FEE] {
            let mut header = valid_header();
            header.base_fee_per_gas = Some(base_fee);
            assert!(
                DogeosConsensus
                    .validate_header(&SealedHeader::seal_slow(header))
                    .is_ok()
            );
        }

        let mut header = valid_header();
        header.base_fee_per_gas = Some(DOGEOS_MAXIMUM_BASE_FEE + 1);
        assert!(matches!(
            DogeosConsensus.validate_header(&SealedHeader::seal_slow(header)),
            Err(ConsensusError::Other(message)) if message.to_string().contains("base fee exceeds")
        ));
    }

    /// Every import path runs this check: the engine tree's payload validator after execution,
    /// and the execution stage after each block of a range. A header that claims a different
    /// gas_used from what executing it actually spent is rejected on both.
    #[test]
    fn header_gas_used_must_equal_executed_gas() {
        use alloy_consensus::{Block, BlockBody, Receipt};
        use dogeos_protocol_types::ScrollTransactionReceipt;
        use dogeos_reth_primitives::ScrollReceipt;

        const EXECUTED_GAS: u64 = 42_000;

        let receipts = vec![ScrollReceipt::Eip1559(ScrollTransactionReceipt::new(
            Receipt {
                status: true.into(),
                cumulative_gas_used: EXECUTED_GAS,
                logs: Vec::new(),
            },
            U256::ZERO,
        ))];
        let logs_bloom = receipts
            .iter()
            .fold(Bloom::ZERO, |bloom, receipt| bloom | receipt.bloom());
        let receipts_root = calculate_receipt_root(
            &receipts
                .iter()
                .map(TxReceipt::with_bloom_ref)
                .collect::<Vec<_>>(),
        );

        let block_with_gas_used = |gas_used| {
            let header = alloy_consensus::Header {
                gas_used,
                receipts_root,
                logs_bloom,
                ..valid_header()
            };
            RecoveredBlock::new_unhashed(Block::new(header, BlockBody::<_>::default()), Vec::new())
        };
        let result = BlockExecutionResult {
            receipts: receipts.clone(),
            requests: Default::default(),
            gas_used: EXECUTED_GAS,
            blob_gas_used: 0,
        };

        assert!(
            DogeosConsensus
                .validate_block_post_execution(
                    &block_with_gas_used(EXECUTED_GAS),
                    &result,
                    None,
                    None
                )
                .is_ok()
        );
        for claimed in [EXECUTED_GAS - 1, EXECUTED_GAS + 1, 0] {
            assert!(
                matches!(
                    DogeosConsensus.validate_block_post_execution(
                        &block_with_gas_used(claimed),
                        &result,
                        None,
                        None,
                    ),
                    Err(ConsensusError::BlockGasUsed { gas, .. })
                        if gas.got == EXECUTED_GAS && gas.expected == claimed
                ),
                "gas_used={claimed} was accepted"
            );
        }
    }

    #[test]
    fn future_header_timestamp_is_rejected() {
        let mut header = valid_header();
        header.timestamp = u64::MAX;
        assert!(DogeosConsensus.validate_header_shape(&header).is_ok());
        assert!(matches!(
            DogeosConsensus.validate_header(&SealedHeader::seal_slow(header)),
            Err(ConsensusError::TimestampIsInPast { .. })
        ));
    }
}
