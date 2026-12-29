//! DogeOS EVM factory and transaction adapters.
//!
//! # Reproducing the `L1GasPriceOracle` runtimes
//!
//! Two oracle runtimes are pinned by tests: the one the `GalileoV2` transition installs (the
//! testnet's canonical runtime, built from upstream scroll-contracts
//! `dfffa0f04bbd1de31ef342e1642a2f9ad9a620fe`) and the one in the mainnet genesis (built from the
//! DogeOS release commit `6d3f02f6e672d0dd38e9f32938ac6b1139f01959`, tag `dogeos-v0.3.0-rc.12`).
//! Both commits pin solc 0.8.24, the optimizer with 200 runs, EVM version `cancun`,
//! `bytecode_hash = "none"` and no via-IR in `foundry.toml`. To rebuild either one, in a
//! scroll-contracts checkout:
//!
//! ```text
//! REF=dfffa0f04bbd1de31ef342e1642a2f9ad9a620fe   # or 6d3f02f6e672d0dd38e9f32938ac6b1139f01959
//! DIR=$(mktemp -d) && git archive "$REF" src foundry.toml | tar -x -C "$DIR" && cd "$DIR"
//! forge build src/L2/predeploys/L1GasPriceOracle.sol
//! jq -r .deployedBytecode.object artifacts/src/L1GasPriceOracle.sol/L1GasPriceOracle.json
//! ```
//!
//! The upstream build is 3,782 bytes, and the release build is 3,834 bytes. The release source
//! adds an explicit revert when `penaltyFactor` is zero in the Galileo fee getter.

#![cfg_attr(not(test), warn(unused_crate_dependencies))]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![cfg_attr(not(feature = "std"), no_std)]

mod tx;
pub use tx::{
    FromTxWithCompressionInfo, ScrollTransactionIntoTxEnv, ToTxWithCompressionInfo,
    WithCompressionInfo, compute_compressed_size, compute_compression_ratio,
};

extern crate alloc;

#[cfg(feature = "std")]
pub mod code_witness;
#[cfg(feature = "std")]
pub use code_witness::{
    CodeWitnessHandle, CodeWitnessInspector, CodeWitnessLimit, DEFAULT_MAX_CODE_WITNESS_BYTES,
};

mod base_fee;
pub mod gas_price_oracle;
pub use base_fee::{
    DEFAULT_BASE_FEE_OVERHEAD, L1_BASE_FEE_PRECISION, MAX_L2_BASE_FEE,
    PRE_TSUKI_V2_MAX_L2_BASE_FEE, ScrollBaseFeeParent, ScrollBaseFeeProvider, base_fee_overhead,
    max_l2_base_fee_at_timestamp, next_block_base_fee_with_overhead,
};
mod l1;
pub use l1::{RethL1BlockInfo, frame_execution_fee_cap};
mod spec;
pub use spec::spec_id_at_timestamp_and_number;
mod system_caller;
pub mod system_contracts;
pub use system_contracts::{
    L2_BASE_FEE_OVERHEAD_SLOT, L2_MESSAGE_QUEUE_ADDRESS, NEXT_MESSAGE_INDEX_SLOT,
    WITHDRAW_TRIE_ROOT_SLOT,
};
mod transitions;
mod witness_state;
pub use witness_state::LoadMessageQueueWitnessState;

mod block;
pub use block::{
    EvmExt, ReceiptBuilderCtx, ScrollBlockExecutionCtx, ScrollBlockExecutor,
    ScrollBlockExecutorFactory, ScrollReceiptBuilder, ScrollTxCompressionInfo,
    ScrollTxCompressionInfos,
};

#[cfg(feature = "std")]
mod build;
#[cfg(feature = "std")]
pub use build::ScrollBlockAssembler;
#[cfg(feature = "std")]
mod config;
#[cfg(feature = "std")]
pub use config::{ScrollEvmConfig, ScrollNextBlockEnvAttributes};
#[cfg(feature = "std")]
mod receipt;
#[cfg(feature = "std")]
pub use receipt::ScrollRethReceiptBuilder;

use alloc::{borrow::Cow, boxed::Box, vec::Vec};
use alloy_consensus::{Transaction, transaction::Recovered};
use alloy_eips::Typed2718;
use alloy_primitives::Address;
use dogeos_evm2::{DogeOSEvm, DogeOSFactory, DogeOSTransaction, DogeOSTypes};
use evm2::{
    Inspector, TxResult, TxResultWithState,
    evm::{Cache, DynDatabase, NonStaticAny, PendingState},
};
use reth_evm::{
    BlockExecutionError, Evm,
    execute::{map_database_error, map_handler_error},
};

pub use dogeos_evm2::l1block::TX_L1_FEE_PRECISION_U256;
pub use dogeos_evm2::{DogeOSBlockEnv, DogeOSSpecId as ScrollSpecId};

mod env;
pub use env::ScrollEvmEnv;

/// Reth execution interface over the guarded DogeOS interpreter.
///
/// Every execution entry point delegates to the facade, preserving its mandatory value guards.
pub struct ScrollEvm<'a> {
    inner: DogeOSEvm<'a>,
}

impl core::fmt::Debug for ScrollEvm<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ScrollEvm")
            .field("spec", &self.inner.config_spec_id())
            .finish_non_exhaustive()
    }
}

impl<'a> ScrollEvm<'a> {
    /// Wraps an interpreter built by the guarded DogeOS factory.
    pub const fn new(inner: DogeOSEvm<'a>) -> Self {
        Self { inner }
    }

    /// Returns the guarded interpreter facade.
    pub const fn inner(&self) -> &DogeOSEvm<'a> {
        &self.inner
    }

    /// Returns the guarded interpreter facade mutably.
    pub const fn inner_mut(&mut self) -> &mut DogeOSEvm<'a> {
        &mut self.inner
    }

    fn transaction_with_compression(
        tx: &Recovered<DogeOSTransaction>,
    ) -> Cow<'_, Recovered<DogeOSTransaction>> {
        if tx.ty() == dogeos_protocol_types::L1_MESSAGE_TRANSACTION_TYPE
            || tx.l1_fee.rlp_bytes.is_none()
            || tx.l1_fee.compression_ratio.is_some() && tx.l1_fee.compressed_size.is_some()
        {
            return Cow::Borrowed(tx);
        }
        let mut transaction = tx.inner().clone();
        let input = transaction.input().clone();
        let inputs = &mut transaction.l1_fee;
        inputs
            .compression_ratio
            .get_or_insert_with(|| compute_compression_ratio(&input));
        if let Some(encoded) = &inputs.rlp_bytes {
            inputs
                .compressed_size
                .get_or_insert_with(|| compute_compressed_size(encoded));
        }
        Cow::Owned(Recovered::new_unchecked(transaction, tx.signer()))
    }
}

impl Evm for ScrollEvm<'_> {
    type EvmTypes = DogeOSTypes;
    type Transaction = DogeOSTransaction;

    fn transact(
        &mut self,
        tx: &Recovered<Self::Transaction>,
    ) -> Result<TxResultWithState<DogeOSTypes>, BlockExecutionError> {
        self.inner
            .transact(&Self::transaction_with_compression(tx))
            .map(|executed| executed.detach())
            .map_err(map_handler_error)
    }

    fn validate_frame_prefix_with_inspector<I>(
        &mut self,
        tx: &Recovered<Self::Transaction>,
        prefix_end: usize,
        mut inspector: I,
    ) -> (
        I,
        Result<evm2::ethereum::eip8141::FrameValidationResult, BlockExecutionError>,
    )
    where
        I: Inspector<DogeOSTypes>,
    {
        let result = self
            .inner
            .validate_frame_prefix_with_inspector(
                &Self::transaction_with_compression(tx),
                prefix_end,
                &mut inspector,
            )
            .map_err(map_handler_error);
        (inspector, result)
    }

    fn transact_commit(
        &mut self,
        tx: &Recovered<Self::Transaction>,
    ) -> Result<TxResult<DogeOSTypes>, BlockExecutionError> {
        self.inner
            .transact(&Self::transaction_with_compression(tx))
            .map(|executed| executed.commit())
            .map_err(map_handler_error)
    }

    fn transact_result(
        &mut self,
        tx: &Recovered<Self::Transaction>,
    ) -> Result<TxResult<DogeOSTypes>, BlockExecutionError> {
        self.inner
            .call_tx(&Self::transaction_with_compression(tx))
            .map_err(map_handler_error)
    }

    fn transact_result_with_inspector<I: Inspector<DogeOSTypes>>(
        &mut self,
        tx: &Recovered<Self::Transaction>,
        inspector: &mut I,
    ) -> Result<TxResult<DogeOSTypes>, BlockExecutionError> {
        self.inner
            .transact_with_inspector(&Self::transaction_with_compression(tx), inspector)
            .map(|executed| executed.discard())
            .map_err(map_handler_error)
    }

    fn transact_with_inspector<I: Inspector<DogeOSTypes> + 'static>(
        &mut self,
        tx: &Recovered<Self::Transaction>,
        mut inspector: I,
    ) -> Result<(I, TxResultWithState<DogeOSTypes>), BlockExecutionError> {
        let result = self
            .inner
            .transact_with_inspector(&Self::transaction_with_compression(tx), &mut inspector)
            .map(|executed| executed.detach())
            .map_err(map_handler_error)?;
        Ok((inspector, result))
    }

    fn set_inspector<I: Inspector<DogeOSTypes> + 'static>(&mut self, inspector: I) {
        self.inner.set_inspector(inspector);
        // Block-level inspectors must observe the explicit pre-execution system calls as well.
        self.inner.set_inspect_system_calls(true);
    }

    unsafe fn with_inspector<I: Inspector<DogeOSTypes> + 'static, R>(
        &mut self,
        f: impl FnOnce(&mut I) -> R,
    ) -> Option<R> {
        let mut inspector = self.inner.inspector_mut()?;
        let erased: &mut dyn NonStaticAny = &mut *inspector;
        if erased.type_id() != core::any::TypeId::of::<I>() {
            return None;
        }
        // SAFETY: The type ID matches and the caller guarantees that I has no lifetime parameters.
        Some(f(unsafe { erased.downcast_mut_unchecked::<I>() }))
    }

    fn take_inspector(&mut self) -> Option<Box<dyn Inspector<DogeOSTypes> + '_>> {
        self.inner.clear_inspector()
    }
    fn state_db_mut(&mut self) -> &mut dyn DynDatabase {
        self.inner.overlay_db_mut()
    }
    fn commit_state(&mut self, state: &PendingState) {
        self.inner.overlay_db_mut().commit_pending(state);
    }
    fn take_state_cache(&mut self) -> Cache {
        core::mem::take(&mut self.inner.overlay_db_mut().cache)
    }
    fn precompile_ids(&self) -> Vec<(Address, evm2::precompiles::PrecompileId)> {
        self.inner.precompile_ids()
    }
    fn has_precompile(&self, address: &Address) -> bool {
        self.inner.has_precompile(address)
    }
    fn account_info(
        &mut self,
        address: &Address,
    ) -> Result<Option<evm2::AccountInfo>, BlockExecutionError> {
        self.inner
            .read_account_info(address)
            .map_err(map_database_error)
    }
    fn move_precompiles(
        &mut self,
        moves: impl IntoIterator<Item = (Address, Address)>,
    ) -> Result<(), evm2::precompiles::MovePrecompileError> {
        self.inner.move_precompiles(moves)
    }
    fn transact_and_discard<R>(
        &mut self,
        tx: &Recovered<Self::Transaction>,
        observe: impl FnOnce(&evm2::ExecutedTx<'_, '_, DogeOSTypes>) -> R,
    ) -> Result<R, BlockExecutionError> {
        let executed = self
            .inner
            .transact(&Self::transaction_with_compression(tx))
            .map_err(map_handler_error)?;
        let observed = observe(&executed);
        drop(executed);
        Ok(observed)
    }
}

/// Factory producing guarded DogeOS interpreters.
#[derive(Debug, Default, Clone, Copy)]
pub struct ScrollEvmFactory;

impl ScrollEvmFactory {
    /// Constructs an interpreter for a native Reth execution environment.
    pub fn create_evm<'a>(&self, db: impl DynDatabase + 'a, env: ScrollEvmEnv) -> ScrollEvm<'a> {
        ScrollEvm::new(
            DogeOSFactory::new(env.version.chain_id).create_with_version(
                env.spec,
                env.block_env,
                db,
                env.version,
            ),
        )
    }

    /// Constructs an interpreter with a user inspector. Mandatory protocol guards remain active.
    pub fn create_evm_with_inspector<'a>(
        &self,
        db: impl DynDatabase + 'a,
        env: ScrollEvmEnv,
        inspector: impl Inspector<DogeOSTypes> + 'a,
    ) -> ScrollEvm<'a> {
        let mut evm = self.create_evm(db, env);
        evm.inner.set_inspector(inspector);
        evm.inner.set_inspect_system_calls(true);
        evm
    }
}

#[cfg(test)]
mod test_utils;

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::*;
    use alloy_consensus::{Signed, TxLegacy};
    use alloy_primitives::{B256, Signature, TxKind, U256};
    use dogeos_evm2::{
        DogeOSSpecId,
        l1block::{
            L1_BASE_FEE_SLOT, L1_BLOB_BASE_FEE_SLOT, L1_BLOB_SCALAR_SLOT, L1_COMMIT_SCALAR_SLOT,
            L1_GAS_PRICE_ORACLE_ADDRESS, PENALTY_FACTOR_SLOT,
        },
    };
    use dogeos_protocol_types::ScrollTxEnvelope;
    use evm2::{AccountInfo, EvmFeatures, evm::InMemoryDB};
    use reth_evm::{EvmEnv, FromRecoveredTx};

    #[derive(Default)]
    struct TestInspector;
    impl Inspector<DogeOSTypes> for TestInspector {}

    fn transaction() -> Recovered<DogeOSTransaction> {
        let tx = TxLegacy {
            gas_limit: 200_000,
            to: TxKind::Call(Address::repeat_byte(0x88)),
            input: vec![0; 512].into(),
            ..Default::default()
        };
        let envelope = ScrollTxEnvelope::from(Signed::new_unchecked(
            tx,
            Signature::test_signature(),
            B256::ZERO,
        ));
        Recovered::from_recovered_tx(Recovered::new_unchecked(
            envelope,
            Address::repeat_byte(0x77),
        ))
    }
    fn evm() -> ScrollEvm<'static> {
        let mut db = InMemoryDB::default();
        db.insert_account_info(
            &Address::repeat_byte(0x77),
            AccountInfo::default().with_balance(U256::from(10u64).pow(U256::from(20))),
        );
        db.insert_account_info(&L1_GAS_PRICE_ORACLE_ADDRESS, AccountInfo::default());
        for (slot, value) in [
            (L1_BASE_FEE_SLOT, 10_000_000_000u64),
            (L1_BLOB_BASE_FEE_SLOT, 1_000_000_000),
            (L1_COMMIT_SCALAR_SLOT, 600_000_000),
            (L1_BLOB_SCALAR_SLOT, 7_400_000_000),
            (PENALTY_FACTOR_SLOT, 10_000),
        ] {
            db.insert_account_storage(&L1_GAS_PRICE_ORACLE_ADDRESS, &slot, &U256::from(value));
        }
        ScrollEvmFactory.create_evm(db, test_utils::env(DogeOSSpecId::TSUKI_V2))
    }

    #[test]
    fn factory_normalizes_directly_constructed_scroll_cfg() {
        let evm = ScrollEvmFactory
            .create_evm(InMemoryDB::default(), test_utils::env(DogeOSSpecId::TSUKI));
        assert_eq!(
            evm.inner().version().tx_gas_limit_cap,
            dogeos_evm2::gas::TSUKI_TX_GAS_LIMIT_CAP
        );
        assert!(evm.inner().version().feature(EvmFeatures::EIP7623));
        assert_eq!(evm.inner().spec_id(), evm2::SpecId::SHANGHAI);
        assert!(!evm.inner().version().feature(EvmFeatures::EIP6780));
    }

    #[test]
    fn every_execution_path_fills_absent_compression_and_charges_exact_data_fee() {
        let tx = transaction();
        let ratio = compute_compression_ratio(tx.input());
        let size = compute_compressed_size(tx.l1_fee.rlp_bytes.as_ref().unwrap());
        for path in 0..6 {
            let mut evm = evm();
            match path {
                0 => {
                    evm.transact(&tx).unwrap();
                }
                1 => {
                    assert!(evm.transact_commit(&tx).unwrap().is_success());
                }
                2 => {
                    assert!(evm.transact_result(&tx).unwrap().is_success());
                }
                3 => {
                    evm.transact_with_inspector(&tx, TestInspector).unwrap();
                }
                4 => {
                    assert!(
                        evm.transact_result_with_inspector(&tx, &mut TestInspector)
                            .unwrap()
                            .is_success()
                    );
                }
                _ => {
                    evm.transact_and_discard(&tx, |_| ()).unwrap();
                }
            }
            let inputs = &evm.inner().tx_env().ext.l1_fee_inputs;
            assert_eq!(inputs.compression_ratio, Some(ratio));
            assert_eq!(inputs.compressed_size, Some(size));
            let expected = evm
                .inner()
                .ext()
                .l1_block_info()
                .try_calculate_tx_l1_cost(
                    tx.l1_fee.rlp_bytes.as_ref().unwrap(),
                    DogeOSSpecId::TSUKI_V2,
                    Some(ratio),
                    Some(size),
                )
                .unwrap();
            assert!(expected > U256::ZERO);
            assert_eq!(evm.l1_fee().unwrap(), expected);
        }
        assert_eq!(tx.l1_fee.compression_ratio, None);
        assert_eq!(tx.l1_fee.compressed_size, None);
    }

    #[test]
    fn compression_completion_preserves_supplied_fields_individually() {
        let tx = transaction();
        for (ratio, size) in [
            (Some(U256::from(3_000_000_000u64)), None),
            (None, Some(17)),
            (Some(U256::MAX), Some(19)),
        ] {
            let transaction = tx.clone().map(|mut tx| {
                tx.l1_fee.compression_ratio = ratio;
                tx.l1_fee.compressed_size = size;
                tx
            });
            let prepared = ScrollEvm::transaction_with_compression(&transaction);
            assert_eq!(
                prepared.l1_fee.compression_ratio,
                Some(ratio.unwrap_or_else(|| compute_compression_ratio(tx.input())))
            );
            assert_eq!(
                prepared.l1_fee.compressed_size,
                Some(size.unwrap_or_else(|| compute_compressed_size(
                    tx.l1_fee.rlp_bytes.as_ref().unwrap()
                )))
            );
        }
    }

    #[test]
    fn detached_discard_and_commit_preserve_native_overlay_semantics() {
        let tx = transaction();
        let sender = tx.signer();
        let mut evm = evm();
        let initial = evm.account_info(&sender).unwrap().unwrap();
        let output = evm.transact(&tx).unwrap();
        assert_eq!(evm.account_info(&sender).unwrap().unwrap(), initial);
        assert!(evm.transact_result(&tx).unwrap().is_success());
        assert_eq!(evm.account_info(&sender).unwrap().unwrap(), initial);
        evm.commit_state(&output.pending_state);
        assert_eq!(evm.account_info(&sender).unwrap().unwrap().nonce, 1);
        assert!(evm.account_info(&sender).unwrap().unwrap().balance < initial.balance);
        let cache = evm.take_state_cache();
        assert_eq!(cache.accounts[&sender].as_ref().unwrap().nonce, 1);
    }

    #[test]
    fn l1_message_execution_never_reports_an_l1_data_fee() {
        let tx = DogeOSTransaction::from_recovered(
            Recovered::new_unchecked(
                dogeos_evm2::L1Message {
                    to: TxKind::Call(Address::repeat_byte(0x88)),
                    gas_limit: 100_000,
                    ..Default::default()
                },
                Address::repeat_byte(0x77),
            ),
            dogeos_evm2::L1FeeInputs {
                rlp_bytes: Some(vec![0xff; 256].into()),
                compression_ratio: Some(U256::MAX),
                compressed_size: Some(200),
            },
        );
        let mut evm = evm();
        assert!(evm.transact(&tx).unwrap().result.is_success());
        assert_eq!(evm.l1_fee().unwrap(), U256::ZERO);
        assert_eq!(evm.inner().tx_env().ext.authorization_list_len, 0);
    }

    #[test]
    fn factory_preserves_rpc_control_flags() {
        let environment = test_utils::env(DogeOSSpecId::TSUKI)
            .with_nonce_check_disabled()
            .with_balance_check_disabled();
        let evm = ScrollEvmFactory.create_evm(InMemoryDB::default(), environment);
        assert!(!evm.inner().feature(EvmFeatures::NONCE_CHECK));
        assert!(!evm.inner().feature(EvmFeatures::BALANCE_CHECK));
        assert!(evm.inner().feature(EvmFeatures::BASE_FEE_CHECK));
    }
}
