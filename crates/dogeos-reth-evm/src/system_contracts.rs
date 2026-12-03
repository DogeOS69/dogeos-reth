//! Storage-layout assumptions about the DogeOS protocol contracts.
//!
//! Reth reads and writes some protocol-contract storage directly, outside contract execution: to
//! compute the base fee, to apply hard-fork transitions, and to build execution witnesses. Every
//! such slot is defined here, named after the Solidity field it holds.
//!
//! The source of truth for each layout is the pinned storage layout in DogeOS69/scroll-contracts,
//! `storage-layouts/<Contract>.json`, which contracts CI checks against the compiled contract. A
//! layout change there, such as a move to OpenZeppelin v5 namespaced storage (EIP-7201), must
//! update the matching constant here. The tests in this module pin every value, so such a change
//! has to be made on purpose.
//!
//! | Contract | Address | Slots reth uses | Layout source |
//! |---|---|---|---|
//! | `L2SystemConfig` | per chain, `l2_system_config_address` in the chain config | `baseFeeOverhead` (101), read for the base fee | `storage-layouts/L2SystemConfig.json` |
//! | `L1GasPriceOracle` | [`L1_GAS_PRICE_ORACLE_ADDRESS`] | slots 0-12, written by the Feynman and `GalileoV2` transitions | `storage-layouts/L1GasPriceOracle.json` |
//! | `L2MessageQueue` | [`L2_MESSAGE_QUEUE_ADDRESS`] | `messageRoot` (0) and `nextMessageIndex` (1), read for the withdraw root and the witness | `storage-layouts/L2MessageQueue.json` |
//! | `L2TxFeeVault` | per chain, `fee_vault_address` in the chain config | none | `storage-layouts/L2TxFeeVault.json` |
//! | `NativeDogeToken` | `revm_scroll::precompile::transfer::NATIVE_DOGE_TOKEN_ADDRESS` | `_totalSupply` (0), written by the Tsuki transition | `storage-layouts/NativeDogeToken.json` |
//!
//! `L2TxFeeVault` is listed for completeness: reth only credits fees to its balance as the block
//! beneficiary and never reads or writes its storage. The genesis document sets its slots 0-3
//! (`owner`, `minWithdrawAmount`, `messenger`, `recipient`).
//!
//! The EVM itself, in revm-scroll's `l1block`, reads the oracle fee slots through its own
//! constants. A test checks that they match the ones here.

use alloy_primitives::{Address, U256, address};

// ---- L2SystemConfig ----

/// Storage slot for `baseFeeOverhead` in the `L2SystemConfig` contract.
///
/// Slot 101 follows from `L2SystemConfig`'s OpenZeppelin 4.9 upgradeable layout: the
/// `Initializable` flags (slot 0) and a 50-slot gap, then `_owner` (slot 51) and a 49-slot gap,
/// so `baseFeeOverhead` is the first slot after 0..=100.
pub const L2_BASE_FEE_OVERHEAD_SLOT: U256 = U256::from_limbs([101, 0, 0, 0]);

// ---- L1GasPriceOracle ----

/// L1 gas price oracle address.
/// <https://scrollscan.com/address/0x5300000000000000000000000000000000000002>
pub const L1_GAS_PRICE_ORACLE_ADDRESS: Address =
    address!("5300000000000000000000000000000000000002");

// forge inspect src/L2/predeploys/L1GasPriceOracle.sol:L1GasPriceOracle storageLayout
// ╭------------------+---------------------+------+--------+-------╮
// | Name             | Type                | Slot | Offset | Bytes |
// +================================================================+
// | owner            | address             | 0    | 0      | 20    |
// |------------------+---------------------+------+--------+-------+
// | l1BaseFee        | uint256             | 1    | 0      | 32    |
// |------------------+---------------------+------+--------+-------+
// | overhead         | uint256             | 2    | 0      | 32    |
// |------------------+---------------------+------+--------+-------+
// | scalar           | uint256             | 3    | 0      | 32    |
// |------------------+---------------------+------+--------+-------+
// | whitelist        | contract IWhitelist | 4    | 0      | 20    |
// |------------------+---------------------+------+--------+-------+
// | l1BlobBaseFee    | uint256             | 5    | 0      | 32    |
// |------------------+---------------------+------+--------+-------+
// | commitScalar     | uint256             | 6    | 0      | 32    |
// |------------------+---------------------+------+--------+-------+
// | blobScalar       | uint256             | 7    | 0      | 32    |
// |------------------+---------------------+------+--------+-------+
// | isCurie          | bool                | 8    | 0      | 1     |
// |------------------+---------------------+------+--------+-------+
// | penaltyThreshold | uint256             | 9    | 0      | 32    |
// |------------------+---------------------+------+--------+-------+
// | penaltyFactor    | uint256             | 10   | 0      | 32    |
// |------------------+---------------------+------+--------+-------+
// | isFeynman        | bool                | 11   | 0      | 1     |
// |------------------+---------------------+------+--------+-------+
// | __gap            | uint248             | 11   | 1      | 31    |
// |------------------+---------------------+------+--------+-------+
// | isGalileo        | bool                | 12   | 0      | 1     |
// ╰------------------+---------------------+------+--------+-------╯

/// Storage slot for `owner` in the `L1GasPriceOracle` contract.
pub const GPO_OWNER_SLOT: U256 = U256::from_limbs([0, 0, 0, 0]);

/// Storage slot for `l1BaseFee` in the `L1GasPriceOracle` contract.
pub const GPO_L1_BASE_FEE_SLOT: U256 = U256::from_limbs([1, 0, 0, 0]);

/// Storage slot for `overhead` in the `L1GasPriceOracle` contract.
pub const GPO_OVERHEAD_SLOT: U256 = U256::from_limbs([2, 0, 0, 0]);

/// Storage slot for `scalar` in the `L1GasPriceOracle` contract.
pub const GPO_SCALAR_SLOT: U256 = U256::from_limbs([3, 0, 0, 0]);

/// Storage slot for `whitelist` in the `L1GasPriceOracle` contract.
pub const GPO_WHITELIST_SLOT: U256 = U256::from_limbs([4, 0, 0, 0]);

/// Storage slot for `blobBaseFee` in the `L1GasPriceOracle` contract.
/// Added in the Curie fork.
pub const GPO_L1_BLOB_BASE_FEE_SLOT: U256 = U256::from_limbs([5, 0, 0, 0]);

/// Storage slot for `commitScalar` in the `L1GasPriceOracle` contract.
/// Added in the Curie fork.
pub const GPO_COMMIT_SCALAR_SLOT: U256 = U256::from_limbs([6, 0, 0, 0]);

/// Storage slot for `blobScalar` in the `L1GasPriceOracle` contract.
/// Added in the Curie fork.
pub const GPO_BLOB_SCALAR_SLOT: U256 = U256::from_limbs([7, 0, 0, 0]);

/// Storage slot for `isCurie` in the `L1GasPriceOracle` contract.
/// Added in the Curie fork.
pub const GPO_IS_CURIE_SLOT: U256 = U256::from_limbs([8, 0, 0, 0]);

/// Storage slot for `penaltyThreshold` in the `L1GasPriceOracle` contract.
/// Added in the Feynman fork. The DogeOS release source renames the field `__penaltyThreshold`
/// (deprecated after Galileo); the slot is unchanged.
pub const GPO_PENALTY_THRESHOLD_SLOT: U256 = U256::from_limbs([9, 0, 0, 0]);

/// Storage slot for `penaltyFactor` in the `L1GasPriceOracle` contract.
/// Added in the Feynman fork.
pub const GPO_PENALTY_FACTOR_SLOT: U256 = U256::from_limbs([10, 0, 0, 0]);

/// Storage slot for `isFeynman` in the `L1GasPriceOracle` contract.
/// Added in the Feynman fork.
pub const GPO_IS_FEYNMAN_SLOT: U256 = U256::from_limbs([11, 0, 0, 0]);

/// Storage slot for `isGalileo` in the `L1GasPriceOracle` contract.
/// Added in the Galileo fork.
pub const GPO_IS_GALILEO_SLOT: U256 = U256::from_limbs([12, 0, 0, 0]);

// ---- L2MessageQueue ----

/// Canonical L2 message queue contract whose state must be included in execution witnesses.
pub const L2_MESSAGE_QUEUE_ADDRESS: Address =
    address!("0x5300000000000000000000000000000000000000");

/// Storage slot for `messageRoot` in the `L2MessageQueue` contract: the withdrawal trie root.
///
/// The legacy Merkle-tree queue of the Chikyu genesis and the hash-chain queue share this slot.
pub const WITHDRAW_TRIE_ROOT_SLOT: U256 = U256::ZERO;

/// Storage slot for `nextMessageIndex` in the `L2MessageQueue` contract.
///
/// The legacy Merkle-tree queue of the Chikyu genesis and the hash-chain queue share this slot.
pub const NEXT_MESSAGE_INDEX_SLOT: U256 = U256::from_limbs([1, 0, 0, 0]);

// ---- NativeDogeToken ----

/// Storage slot for `_totalSupply` in the `NativeDogeToken` contract.
pub const NATIVE_DOGE_TOKEN_TOTAL_SUPPLY_SLOT: U256 = U256::ZERO;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn l2_system_config_overhead_slot_is_101() {
        assert_eq!(L2_BASE_FEE_OVERHEAD_SLOT, U256::from(101));
    }

    #[test]
    fn l1_gas_price_oracle_slots_are_pinned() {
        assert_eq!(
            L1_GAS_PRICE_ORACLE_ADDRESS,
            address!("5300000000000000000000000000000000000002")
        );
        let slots = [
            GPO_OWNER_SLOT,
            GPO_L1_BASE_FEE_SLOT,
            GPO_OVERHEAD_SLOT,
            GPO_SCALAR_SLOT,
            GPO_WHITELIST_SLOT,
            GPO_L1_BLOB_BASE_FEE_SLOT,
            GPO_COMMIT_SCALAR_SLOT,
            GPO_BLOB_SCALAR_SLOT,
            GPO_IS_CURIE_SLOT,
            GPO_PENALTY_THRESHOLD_SLOT,
            GPO_PENALTY_FACTOR_SLOT,
            GPO_IS_FEYNMAN_SLOT,
            GPO_IS_GALILEO_SLOT,
        ];
        let expected: [U256; 13] = core::array::from_fn(U256::from);
        assert_eq!(slots, expected);
    }

    /// The EVM reads the oracle fee inputs through revm-scroll's own constants.
    #[test]
    fn l1_gas_price_oracle_slots_match_revm_scroll() {
        use revm_scroll::l1block;

        assert_eq!(
            L1_GAS_PRICE_ORACLE_ADDRESS,
            l1block::L1_GAS_PRICE_ORACLE_ADDRESS
        );
        for (ours, theirs) in [
            (GPO_L1_BASE_FEE_SLOT, l1block::L1_BASE_FEE_SLOT),
            (GPO_OVERHEAD_SLOT, l1block::L1_OVERHEAD_SLOT),
            (GPO_SCALAR_SLOT, l1block::L1_SCALAR_SLOT),
            (GPO_L1_BLOB_BASE_FEE_SLOT, l1block::L1_BLOB_BASE_FEE_SLOT),
            (GPO_COMMIT_SCALAR_SLOT, l1block::L1_COMMIT_SCALAR_SLOT),
            (GPO_BLOB_SCALAR_SLOT, l1block::L1_BLOB_SCALAR_SLOT),
            (GPO_PENALTY_THRESHOLD_SLOT, l1block::PENALTY_THRESHOLD_SLOT),
            (GPO_PENALTY_FACTOR_SLOT, l1block::PENALTY_FACTOR_SLOT),
        ] {
            assert_eq!(ours, theirs);
        }
    }

    #[test]
    fn l2_message_queue_slots_are_pinned() {
        assert_eq!(
            L2_MESSAGE_QUEUE_ADDRESS,
            address!("5300000000000000000000000000000000000000")
        );
        assert_eq!(WITHDRAW_TRIE_ROOT_SLOT, U256::from(0));
        assert_eq!(NEXT_MESSAGE_INDEX_SLOT, U256::from(1));
    }

    #[test]
    fn native_doge_token_total_supply_slot_is_0() {
        assert_eq!(NATIVE_DOGE_TOKEN_TOTAL_SUPPLY_SLOT, U256::from(0));
    }
}
