//! Native Reth block execution with DogeOS protocol transitions and receipts.

mod receipt_builder;
pub use receipt_builder::{ReceiptBuilderCtx, ScrollReceiptBuilder};

use alloc::{boxed::Box, sync::Arc, vec::Vec};
use alloy_consensus::{Transaction, TxReceipt};
use alloy_eip7928::{BlockAccessIndex, BlockAccessList};
use alloy_eips::{Encodable2718, Typed2718};
use alloy_primitives::{B256, U256};
use dogeos_chainspec::{ChainConfig, ScrollChainConfig};
use dogeos_evm2::{DogeOSTransaction, DogeOSTypes};
use dogeos_hardforks::{DogeosHardfork, DogeosHardforks};
use evm2::{
    TxResultWithState,
    block::{BlockExecutionResult, BlockState},
    evm::{DynDatabase, PendingState},
};
use reth_evm::{
    BlockExecutionError, BlockExecutionOutput, BlockExecutor, BlockExecutorFactory,
    BlockTransactionResult, BlockValidationError, BundleState, Evm, ExecutorTx, FromRecoveredTx,
    FromTxWithEncoded, GasOutput, RecoveredTx, StateUpdate,
};

use crate::{
    FromTxWithCompressionInfo, ScrollEvm, ScrollEvmEnv, ScrollEvmFactory, ToTxWithCompressionInfo,
    system_caller::ScrollSystemCaller,
    transitions::{
        apply_feynman_hard_fork, apply_galileo_v2_hard_fork, apply_tsuki_hard_fork,
        apply_tsuki_v2_hard_fork,
    },
};

/// Compression ratio (scaled by 1e9) and compressed signed-envelope size.
pub type ScrollTxCompressionInfo = (U256, usize);
/// Per-transaction compression inputs in block order.
pub type ScrollTxCompressionInfos = Vec<ScrollTxCompressionInfo>;

/// Detached execution result and DogeOS receipt metadata.
#[derive(Debug)]
pub struct ScrollTxResult {
    /// Native result and unaccepted state.
    pub result: TxResultWithState<DogeOSTypes>,
    /// L1 data fee, zero for L1 messages.
    pub l1_fee: U256,
    /// Consensus transaction type byte.
    pub tx_type: u8,
}

impl BlockTransactionResult<DogeOSTypes> for ScrollTxResult {
    fn result(&self) -> &TxResultWithState<DogeOSTypes> {
        &self.result
    }
    fn into_result(self) -> TxResultWithState<DogeOSTypes> {
        self.result
    }
}

/// Inputs not present in the EVM block environment.
#[derive(Debug, Default, Clone)]
pub struct ScrollBlockExecutionCtx {
    /// Parent hash supplied to the explicit history-contract call.
    pub parent_hash: B256,
}

/// Executes one DogeOS block and persists exactly its accepted writes.
pub struct ScrollBlockExecutor<'a, R: ScrollReceiptBuilder, Spec> {
    spec: Spec,
    receipt_builder: R,
    evm: ScrollEvm<'a>,
    ctx: ScrollBlockExecutionCtx,
    receipts: Vec<R::Receipt>,
    gas_used: u64,
    state: BlockState,
    state_hook: Option<Box<dyn FnMut(StateUpdate) + Send>>,
}

impl<R: ScrollReceiptBuilder, Spec: core::fmt::Debug> core::fmt::Debug
    for ScrollBlockExecutor<'_, R, Spec>
{
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ScrollBlockExecutor")
            .field("spec", &self.spec)
            .field("gas_used", &self.gas_used)
            .finish_non_exhaustive()
    }
}

impl<'a, R: ScrollReceiptBuilder, Spec> ScrollBlockExecutor<'a, R, Spec> {
    /// Creates a block executor. No state is accepted until a commit path is called.
    pub fn new(
        evm: ScrollEvm<'a>,
        ctx: ScrollBlockExecutionCtx,
        spec: Spec,
        receipt_builder: R,
    ) -> Self {
        Self {
            evm,
            ctx,
            spec,
            receipt_builder,
            receipts: Vec::new(),
            gas_used: 0,
            state: BlockState::new(),
            state_hook: None,
        }
    }
    /// Returns network fork rules.
    pub const fn spec(&self) -> &Spec {
        &self.spec
    }

    fn record_state(&mut self, state: &PendingState) {
        let mut update = StateUpdate::default();
        for changes in state.changes().account_changes() {
            self.state
                .commit_account_changes(changes, self.state_hook.as_ref().map(|_| &mut update));
        }
        if !update.is_empty()
            && let Some(hook) = &mut self.state_hook
        {
            hook(update);
        }
    }

    /// Clears the installed state hook, dropping it immediately.
    pub fn clear_state_hook(&mut self) {
        self.state_hook = None;
    }
}

impl<R, Spec> ScrollBlockExecutor<'_, R, Spec>
where
    R: ScrollReceiptBuilder<Transaction: Transaction + Encodable2718, Receipt: TxReceipt>,
    Spec: DogeosHardforks + ChainConfig<Config = ScrollChainConfig>,
    DogeOSTransaction: FromRecoveredTx<R::Transaction>
        + FromTxWithEncoded<R::Transaction>
        + FromTxWithCompressionInfo<R::Transaction>,
{
    /// Executes a block with supplied compression inputs, rejecting count mismatches.
    pub fn execute_block_with_compression_cache(
        mut self,
        transactions: impl IntoIterator<
            Item = impl ExecutorTx<Self> + ToTxWithCompressionInfo<R::Transaction>,
        >,
        compression_infos: impl IntoIterator<Item = ScrollTxCompressionInfo>,
    ) -> Result<BlockExecutionOutput<R::Receipt>, BlockExecutionError> {
        self.apply_pre_execution_changes()?;
        let mut infos = compression_infos.into_iter();
        for tx in transactions {
            let Some((ratio, size)) = infos.next() else {
                return Err(BlockExecutionError::msg(
                    "fewer compression infos than transactions",
                ));
            };
            self.execute_transaction(&tx.with_compression_info(ratio, size))?;
        }
        if infos.next().is_some() {
            return Err(BlockExecutionError::msg(
                "more compression infos than transactions",
            ));
        }
        self.finish()
    }
}

impl<'a, R, Spec> BlockExecutor for ScrollBlockExecutor<'a, R, Spec>
where
    R: ScrollReceiptBuilder<Transaction: Transaction + Encodable2718, Receipt: TxReceipt>,
    Spec: DogeosHardforks + ChainConfig<Config = ScrollChainConfig>,
{
    type Transaction = R::Transaction;
    type Receipt = R::Receipt;
    type Evm = ScrollEvm<'a>;
    type TransactionResultWithState = ScrollTxResult;
    type BlockAccessList = evm2::evm::Bal;

    fn evm(&self) -> &Self::Evm {
        &self.evm
    }
    fn evm_mut(&mut self) -> &mut Self::Evm {
        &mut self.evm
    }
    fn set_state_hook(&mut self, hook: impl FnMut(StateUpdate) + Send + 'static) -> bool {
        self.state_hook = Some(Box::new(hook));
        true
    }
    fn convert_block_access_list(
        _: &BlockAccessList,
    ) -> Result<Self::BlockAccessList, BlockExecutionError> {
        Err(BlockExecutionError::msg(
            "DogeOS does not support block access lists",
        ))
    }
    fn set_block_access_list(&mut self, _: Arc<Self::BlockAccessList>) {}
    fn set_block_access_index(&mut self, _: BlockAccessIndex) {}
    fn enable_block_access_list_builder(&mut self) {}
    fn take_block_access_list(&mut self) -> Option<BlockAccessList> {
        None
    }

    fn apply_pre_execution_changes(&mut self) -> Result<(), BlockExecutionError> {
        let timestamp = self.evm.inner().block().timestamp.saturating_to();
        let system_config = self.spec.chain_config().l1_config.l2_system_config_address;
        let db = self.evm.inner_mut().overlay_db_mut();
        // Include the account even when absent; storage-only reads do not populate native accounts.
        db.get_account(&system_config)
            .map_err(reth_evm::execute::map_database_error)?;
        db.get_storage(&system_config, &crate::L2_BASE_FEE_OVERHEAD_SLOT)
            .map_err(reth_evm::execute::map_database_error)?;
        if self
            .spec
            .dogeos_fork_activation(DogeosHardfork::Feynman)
            .active_at_timestamp(timestamp)
        {
            let state = apply_feynman_hard_fork(self.evm.inner_mut().overlay_db_mut())
                .map_err(reth_evm::execute::map_database_error)?;
            self.record_state(&state);
        }
        if self
            .spec
            .dogeos_fork_activation(DogeosHardfork::GalileoV2)
            .active_at_timestamp(timestamp)
        {
            let state = apply_galileo_v2_hard_fork(self.evm.inner_mut().overlay_db_mut())
                .map_err(reth_evm::execute::map_database_error)?;
            self.record_state(&state);
        }
        if self
            .spec
            .dogeos_fork_activation(DogeosHardfork::Tsuki)
            .active_at_timestamp(timestamp)
        {
            let state = apply_tsuki_hard_fork(self.evm.inner_mut().overlay_db_mut())
                .map_err(reth_evm::execute::map_database_error)?;
            self.record_state(&state);
        }
        if self.spec.is_tsuki_v2_active_at_timestamp(timestamp) {
            let state = apply_tsuki_v2_hard_fork(self.evm.inner_mut().overlay_db_mut())
                .map_err(reth_evm::execute::map_database_error)?;
            self.record_state(&state);
        }
        if let Some(output) = ScrollSystemCaller::new(&self.spec)
            .apply_blockhashes_contract_call(self.ctx.parent_hash, &mut self.evm)?
        {
            self.evm.commit_state(&output.pending_state);
            self.record_state(&output.pending_state);
        }
        Ok(())
    }
    fn into_state(self) -> BundleState {
        self.state.into_bundle()
    }
    fn validate_transaction_gas_limit(
        &mut self,
        gas_limit: u64,
    ) -> Result<(), BlockExecutionError> {
        let available = self
            .evm
            .inner()
            .block()
            .gas_limit
            .saturating_to::<u64>()
            .saturating_sub(self.gas_used);
        if gas_limit > available {
            return Err(
                BlockValidationError::TransactionGasLimitMoreThanAvailableBlockGas {
                    transaction_gas_limit: gas_limit,
                    block_available_gas: available,
                }
                .into(),
            );
        }
        Ok(())
    }
    fn execute_transaction_without_commit(
        &mut self,
        tx: impl ExecutorTx<Self>,
    ) -> Result<ScrollTxResult, BlockExecutionError> {
        let (tx_env, recovered) = tx.into_parts();
        let tx = recovered.tx();
        let reservation = if let Some(frame) = tx.frame_transaction() {
            evm2::ethereum::eip8141::FrameGas::calculate(frame, self.evm.inner().version())
                .map_err(|error| {
                    evm2::block::ethereum::execution::map_transaction_error(
                        error,
                        tx.canonical_hash(),
                    )
                })?
                .maximum
        } else {
            tx.gas_limit()
        };
        self.validate_transaction_gas_limit(reservation)?;
        if tx.is_eip4844() {
            return Err(evm2::block::ethereum::execution::map_transaction_error(
                evm2::registry::HandlerError::UnsupportedTransactionType(tx.ty()),
                tx.canonical_hash(),
            ));
        }
        let tx_env = ScrollEvm::transaction_with_compression(&tx_env);
        let result = self
            .evm
            .inner_mut()
            .transact(&tx_env)
            .map(|executed| executed.detach())
            .map_err(|error| {
                evm2::block::ethereum::execution::map_transaction_error(error, tx.canonical_hash())
            })?;
        let l1_fee = self.evm.l1_fee()?;
        Ok(ScrollTxResult {
            result,
            l1_fee,
            tx_type: tx.ty(),
        })
    }
    fn commit_transaction(
        &mut self,
        output: ScrollTxResult,
    ) -> Result<GasOutput, BlockExecutionError> {
        let ScrollTxResult {
            result,
            l1_fee,
            tx_type,
        } = output;
        let gas_used = result.result.tx_gas_used();
        self.gas_used = self
            .gas_used
            .checked_add(gas_used)
            .ok_or_else(|| BlockExecutionError::msg("block gas used overflow"))?;
        self.evm.commit_state(&result.pending_state);
        self.record_state(&result.pending_state);
        self.receipts
            .push(self.receipt_builder.build_receipt(ReceiptBuilderCtx {
                tx_type,
                result: result.result,
                cumulative_gas_used: self.gas_used,
                l1_fee,
            }));
        Ok(GasOutput::new(gas_used, 0))
    }
    fn receipts(&self) -> &[Self::Receipt] {
        &self.receipts
    }
    fn finish_with_block_access_list(
        self,
    ) -> Result<(BlockExecutionOutput<R::Receipt>, Option<BlockAccessList>), BlockExecutionError>
    {
        let result = BlockExecutionResult {
            receipts: self.receipts,
            requests: Default::default(),
            gas_used: self.gas_used,
            blob_gas_used: 0,
        };
        Ok((
            BlockExecutionOutput::new(result, self.state.into_bundle()),
            None,
        ))
    }
}

/// DogeOS fee metadata exposed by the guarded interpreter.
pub trait EvmExt: Evm {
    /// Returns the last data fee, zero for an L1 message or a simulation with fee charging disabled.
    fn l1_fee(&self) -> Result<U256, BlockExecutionError>;
}

impl EvmExt for ScrollEvm<'_> {
    fn l1_fee(&self) -> Result<U256, BlockExecutionError> {
        if !self.inner().feature(evm2::EvmFeatures::FEE_CHARGE) {
            return Ok(U256::ZERO);
        }
        let tx = &self.inner().tx_env().ext.l1_fee_inputs;
        let Some(encoded) = &tx.rlp_bytes else {
            return Ok(U256::ZERO);
        };
        self.inner()
            .ext()
            .l1_block_info()
            .try_calculate_tx_l1_cost(
                encoded,
                self.inner().config_spec_id(),
                tx.compression_ratio,
                tx.compressed_size,
            )
            .map_err(BlockExecutionError::other)
    }
}

/// Factory binding the guarded interpreter to network rules and receipts.
#[derive(Debug, Clone)]
pub struct ScrollBlockExecutorFactory<R, Spec> {
    receipt_builder: R,
    spec: Spec,
    evm_factory: ScrollEvmFactory,
}

impl<R, Spec> ScrollBlockExecutorFactory<R, Spec> {
    /// Creates a block executor factory.
    pub const fn new(receipt_builder: R, spec: Spec, evm_factory: ScrollEvmFactory) -> Self {
        Self {
            receipt_builder,
            spec,
            evm_factory,
        }
    }
    /// Returns the receipt builder.
    pub const fn receipt_builder(&self) -> &R {
        &self.receipt_builder
    }
    /// Returns network rules.
    pub const fn spec(&self) -> &Spec {
        &self.spec
    }
    /// Returns the guarded EVM factory.
    pub const fn evm_factory(&self) -> &ScrollEvmFactory {
        &self.evm_factory
    }
}

impl<R, Spec> BlockExecutorFactory for ScrollBlockExecutorFactory<R, Spec>
where
    R: ScrollReceiptBuilder<
            Transaction: Transaction
                             + Encodable2718
                             + core::fmt::Debug
                             + Clone
                             + Send
                             + Sync
                             + 'static,
            Receipt: TxReceipt,
        >,
    Spec: DogeosHardforks + ChainConfig<Config = ScrollChainConfig> + Clone,
{
    type EvmFactory = ScrollEvmFactory;
    type EvmTypes = DogeOSTypes;
    type Transaction = R::Transaction;
    type Receipt = R::Receipt;
    type Evm<'a> = ScrollEvm<'a>;
    type EvmEnv = ScrollEvmEnv;
    type ExecutionCtx<'a>
        = ScrollBlockExecutionCtx
    where
        Self: 'a;
    type Executor<'a>
        = ScrollBlockExecutor<'a, &'a R, Spec>
    where
        Self: 'a;
    fn create_executor<'a>(
        &'a self,
        evm: Self::Evm<'a>,
        ctx: Self::ExecutionCtx<'a>,
    ) -> Self::Executor<'a>
    where
        Self: 'a,
    {
        ScrollBlockExecutor::new(evm, ctx, self.spec.clone(), &self.receipt_builder)
    }
    fn evm_factory(&self) -> &Self::EvmFactory {
        &self.evm_factory
    }
    fn evm_with_env<'a, DB: DynDatabase + 'a>(&self, db: DB, env: ScrollEvmEnv) -> ScrollEvm<'a> {
        self.evm_factory.create_evm(db, env)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        L2_MESSAGE_QUEUE_ADDRESS, ScrollRethReceiptBuilder, TX_L1_FEE_PRECISION_U256,
        WITHDRAW_TRIE_ROOT_SLOT, test_utils::env,
    };
    use alloy_consensus::{Signed, TxLegacy, transaction::Recovered};
    use alloy_primitives::{Address, Bytes, Signature, TxKind, keccak256};
    use dogeos_chainspec::{DOGEOS_CHIKYU, DOGEOS_MAINNET, DogeosChainSpec};
    use dogeos_evm2::{DogeOSSpecId, precompile::transfer::NATIVE_DOGE_TOKEN_ADDRESS};
    use evm2::{AccountInfo, TxResult, evm::InMemoryDB};
    use reth_evm::witness::ExecutionWitnessRecord;
    use reth_storage_api::{HashedPostStateProvider, StateProofProvider};
    use reth_storage_errors::provider::{ProviderError, ProviderResult};
    use reth_trie_common::bundle_state::AccountInfoRevert;
    use reth_trie_common::{
        AccountProof, DecodedMultiProofV2, ExecutionWitnessMode, HashedPostState,
        MultiProofTargetsV2,
    };
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    fn empty_state_evm() -> ScrollEvm<'static> {
        ScrollEvmFactory.create_evm(InMemoryDB::default(), env(DogeOSSpecId::TSUKI))
    }
    type RecordedUpdates = Arc<Mutex<Vec<Vec<Address>>>>;

    fn recording_hook() -> (RecordedUpdates, impl FnMut(StateUpdate) + Send + 'static) {
        let updates = Arc::new(Mutex::new(Vec::new()));
        let clone = Arc::clone(&updates);
        (updates, move |state: StateUpdate| {
            let mut keys = state
                .accounts
                .iter()
                .map(|account| account.address)
                .collect::<Vec<_>>();
            keys.sort_unstable();
            clone.lock().unwrap().push(keys);
        })
    }
    fn executor() -> ScrollBlockExecutor<'static, ScrollRethReceiptBuilder, Arc<DogeosChainSpec>> {
        ScrollBlockExecutor::new(
            empty_state_evm(),
            ScrollBlockExecutionCtx::default(),
            DOGEOS_MAINNET.clone(),
            ScrollRethReceiptBuilder,
        )
    }
    fn transaction_result(address: Address) -> ScrollTxResult {
        let mut state = PendingState::default();
        state.insert_account(
            address,
            None,
            Some(AccountInfo::default().with_balance(U256::ONE)),
        );
        ScrollTxResult {
            result: TxResultWithState {
                result: TxResult::<DogeOSTypes>::default(),
                pending_state: state,
                ..Default::default()
            },
            l1_fee: U256::ZERO,
            tx_type: 0,
        }
    }
    fn execute_with_compression_infos(
        tx_count: u64,
        info_count: usize,
    ) -> Result<BlockExecutionOutput<dogeos_reth_primitives::ScrollReceipt>, BlockExecutionError>
    {
        let transactions = (0..tx_count)
            .map(|nonce| {
                dogeos_reth_primitives::ScrollTransactionSigned::from(Signed::new_unchecked(
                    TxLegacy {
                        nonce,
                        gas_limit: 21_000,
                        to: TxKind::Call(Address::repeat_byte(0x66)),
                        ..Default::default()
                    },
                    Signature::test_signature(),
                    B256::ZERO,
                ))
            })
            .collect::<Vec<_>>();
        executor().execute_block_with_compression_cache(
            transactions
                .iter()
                .map(|tx| Recovered::new_unchecked(tx, Address::repeat_byte(0x55))),
            vec![(TX_L1_FEE_PRECISION_U256, 1); info_count],
        )
    }
    #[test]
    fn compression_cache_executes_every_transaction_when_counts_match() {
        assert_eq!(
            execute_with_compression_infos(3, 3).unwrap().receipts.len(),
            3
        );
    }
    #[test]
    fn compression_cache_rejects_mismatched_counts() {
        for (count, message) in [
            (2, "fewer compression infos than transactions"),
            (4, "more compression infos than transactions"),
        ] {
            assert_eq!(
                execute_with_compression_infos(3, count)
                    .unwrap_err()
                    .to_string(),
                message
            );
        }
    }
    #[test]
    fn executor_forwards_transaction_state_hooks_with_receipt_indices() {
        let mut executor = executor();
        let (updates, hook) = recording_hook();
        assert!(executor.set_state_hook(hook));
        let first = Address::repeat_byte(0x11);
        let second = Address::repeat_byte(0x22);
        executor
            .commit_transaction(transaction_result(first))
            .unwrap();
        executor
            .commit_transaction(transaction_result(second))
            .unwrap();
        assert_eq!(*updates.lock().unwrap(), [vec![first], vec![second]]);
        assert_eq!(executor.receipts.len(), 2);
        let bundle = executor.into_state();
        assert_eq!(
            bundle.state[&first].info.as_ref().unwrap().balance,
            U256::ONE
        );
        assert_eq!(
            bundle.state[&second].info.as_ref().unwrap().balance,
            U256::ONE
        );
    }
    #[test]
    fn rejected_transaction_preserves_hash_nonce_classification_and_state() {
        let sender = Address::repeat_byte(0x55);
        let mut db = InMemoryDB::default();
        db.insert_account_info(&sender, AccountInfo::default().with_nonce(1));
        let evm = ScrollEvmFactory.create_evm(db, env(DogeOSSpecId::TSUKI));
        let mut executor = ScrollBlockExecutor::new(
            evm,
            ScrollBlockExecutionCtx::default(),
            DOGEOS_MAINNET.clone(),
            ScrollRethReceiptBuilder,
        );
        let (updates, hook) = recording_hook();
        executor.set_state_hook(hook);
        let tx = dogeos_reth_primitives::ScrollTransactionSigned::from(Signed::new_unchecked(
            TxLegacy {
                gas_limit: 21_000,
                to: TxKind::Call(Address::repeat_byte(0x66)),
                ..Default::default()
            },
            Signature::test_signature(),
            B256::repeat_byte(0x99),
        ));
        let error = executor
            .execute_transaction_without_commit(Recovered::new_unchecked(&tx, sender))
            .unwrap_err();
        let BlockExecutionError::Validation(BlockValidationError::InvalidTx { hash, error }) =
            error
        else {
            panic!("expected transaction validation error");
        };
        assert_eq!(hash, tx.trie_hash());
        assert!(error.is_nonce_too_low());
        assert_eq!(
            error
                .as_any()
                .downcast_ref::<evm2::registry::HandlerError>(),
            Some(&evm2::registry::HandlerError::InvalidNonce {
                expected: 1,
                got: 0
            })
        );
        assert!(updates.lock().unwrap().is_empty());
        assert!(executor.receipts().is_empty());
        assert!(executor.into_state().state.is_empty());
    }

    #[test]
    fn kasei_frame_block_receipt_reports_payer_da_and_execution_charge() {
        use alloy_consensus::TxEip8141;
        use alloy_eips::eip8141::{Frame, FrameLimits, FrameMode, TransactionFees};
        use dogeos_evm2::l1block::{
            L1_BASE_FEE_SLOT, L1_COMMIT_SCALAR_SLOT, L1_GAS_PRICE_ORACLE_ADDRESS,
        };
        use evm2::bytecode::Bytecode;
        let sender = Address::repeat_byte(0xa0);
        let payer = Address::repeat_byte(0xb0);
        let beneficiary = Address::repeat_byte(0xc0);
        let balance = U256::from(10_000_000);
        let mut db = InMemoryDB::default();
        for (address, scope, amount) in [(sender, 2, U256::ZERO), (payer, 1, balance)] {
            db.insert_account_info(
                &address,
                AccountInfo::default()
                    .with_balance(amount)
                    .with_code(Bytecode::new_legacy(Bytes::from(vec![
                        0x60, scope, 0x5f, 0x5f, 0xaa,
                    ]))),
            );
        }
        db.insert_account_storage(&L1_GAS_PRICE_ORACLE_ADDRESS, &L1_BASE_FEE_SLOT, &U256::ONE);
        db.insert_account_storage(
            &L1_GAS_PRICE_ORACLE_ADDRESS,
            &L1_COMMIT_SCALAR_SLOT,
            &TX_L1_FEE_PRECISION_U256,
        );
        let mut environment = env(DogeOSSpecId::KASEI);
        environment.block_env.basefee = U256::ONE;
        environment.block_env.beneficiary = beneficiary;
        let mut executor = ScrollBlockExecutor::new(
            ScrollEvmFactory.create_evm(db, environment),
            ScrollBlockExecutionCtx::default(),
            DOGEOS_MAINNET.clone(),
            ScrollRethReceiptBuilder,
        );
        let frame = |address: Address, flags| Frame {
            mode: FrameMode::Verify,
            target: address.into(),
            flags,
            limits: FrameLimits {
                execution: 50_000,
                state: 0,
            },
            ..Default::default()
        };
        let tx: dogeos_reth_primitives::ScrollTransactionSigned = TxEip8141 {
            chain_id: 1,
            sender,
            frames: vec![frame(sender, 2), frame(payer, 1)],
            fees: TransactionFees {
                max_fee: U256::from(1_000_000),
                max_priority_fee_per_gas: U256::ONE,
            },
            ..Default::default()
        }
        .into();
        executor
            .execute_transaction(Recovered::new_unchecked(&tx, sender))
            .unwrap();
        let dogeos_reth_primitives::ScrollReceipt::Eip8141 { receipt, l1_fee } =
            &executor.receipts()[0]
        else {
            panic!("expected frame receipt")
        };
        assert_eq!(receipt.payload().payer, payer);
        assert_eq!(receipt.payload().frame_receipts.len(), 2);
        assert!(*l1_fee > U256::ZERO);
        let charge = U256::from(executor.gas_used) * U256::from(2) + *l1_fee;
        assert_eq!(
            executor.evm.account_info(&sender).unwrap().unwrap().balance,
            U256::ZERO
        );
        assert_eq!(
            executor.evm.account_info(&payer).unwrap().unwrap().balance,
            balance - charge
        );
        assert_eq!(
            executor
                .evm
                .account_info(&beneficiary)
                .unwrap()
                .unwrap()
                .balance,
            charge
        );
    }

    #[test]
    fn simulated_block_without_fee_charging_reports_zero_l1_fee() {
        let sender = Address::repeat_byte(0x55);
        let mut db = InMemoryDB::default();
        db.insert_account_info(
            &sender,
            AccountInfo::default().with_balance(U256::from(100)),
        );
        let mut environment = env(DogeOSSpecId::TSUKI_V2);
        environment
            .version
            .features
            .remove(evm2::EvmFeatures::FEE_CHARGE);
        environment
            .version
            .features
            .remove(evm2::EvmFeatures::BALANCE_CHECK);
        environment
            .version
            .features
            .remove(evm2::EvmFeatures::BALANCE_TOP_UP);
        let evm = ScrollEvmFactory.create_evm(db, environment);
        let mut executor = ScrollBlockExecutor::new(
            evm,
            ScrollBlockExecutionCtx::default(),
            DOGEOS_MAINNET.clone(),
            ScrollRethReceiptBuilder,
        );
        let tx = dogeos_reth_primitives::ScrollTransactionSigned::from(Signed::new_unchecked(
            TxLegacy {
                gas_price: 1_000_000_000,
                gas_limit: 100_000,
                to: TxKind::Call(Address::repeat_byte(0x66)),
                input: vec![0; 256].into(),
                ..Default::default()
            },
            Signature::test_signature(),
            B256::ZERO,
        ));
        let output = executor
            .execute_transaction_without_commit(Recovered::new_unchecked(&tx, sender))
            .unwrap();
        assert_eq!(output.l1_fee, U256::ZERO);
        // Even metadata retained from a simulation must not re-enable fee calculation.
        assert!(
            executor
                .evm
                .inner()
                .tx_env()
                .ext
                .l1_fee_inputs
                .rlp_bytes
                .is_some()
        );
        executor.commit_transaction(output).unwrap();
        assert_eq!(executor.receipts()[0].l1_fee(), U256::ZERO);
        assert_eq!(
            executor.evm.account_info(&sender).unwrap().unwrap().balance,
            U256::from(100)
        );
        assert!(executor.gas_used > 0);
    }

    #[test]
    fn history_call_emits_exactly_one_state_hook_and_persists_its_write() {
        let history = alloy_eips::eip2935::HISTORY_STORAGE_ADDRESS;
        let mut db = InMemoryDB::default();
        for (address, account) in &DOGEOS_MAINNET.genesis.alloc {
            let info = AccountInfo::default()
                .with_balance(account.balance)
                .with_nonce(account.nonce.unwrap_or_default())
                .with_code(evm2::bytecode::Bytecode::new_raw(
                    account.code.clone().unwrap_or_default(),
                ));
            db.insert_account_info(address, info);
            for (slot, value) in account.storage_slots() {
                db.insert_account_storage(address, &U256::from_be_bytes(slot.0), &value);
            }
        }
        let mut environment = env(DogeOSSpecId::TSUKI_V2);
        environment.block_env.number = U256::ONE;
        environment.block_env.timestamp = U256::from(DOGEOS_MAINNET.genesis_timestamp() + 1);
        let parent_hash = B256::repeat_byte(0x42);
        let evm = ScrollEvmFactory.create_evm(db, environment);
        let mut executor = ScrollBlockExecutor::new(
            evm,
            ScrollBlockExecutionCtx { parent_hash },
            DOGEOS_MAINNET.clone(),
            ScrollRethReceiptBuilder,
        );
        let (updates, hook) = recording_hook();
        executor.set_state_hook(hook);
        executor.apply_pre_execution_changes().unwrap();
        assert_eq!(*updates.lock().unwrap(), [vec![history]]);
        let output = executor.finish().unwrap();
        assert_eq!(
            output.storage(&history, U256::ZERO),
            Some(U256::from_be_bytes(parent_hash.0))
        );
        assert!(output.receipts.is_empty());
        assert_eq!(output.gas_used, 0);
    }

    #[test]
    fn executor_forwards_pre_block_transition_state_hooks() {
        let mut executor = executor();
        let (updates, hook) = recording_hook();
        executor.set_state_hook(hook);
        executor.apply_pre_execution_changes().unwrap();
        let updates = updates.lock().unwrap();
        assert_eq!(updates.len(), 3);
        assert_eq!(
            updates
                .iter()
                .filter(|keys| keys.contains(&crate::system_contracts::L1_GAS_PRICE_ORACLE_ADDRESS))
                .count(),
            2
        );
        assert_eq!(
            updates
                .iter()
                .filter(|keys| keys.contains(&NATIVE_DOGE_TOKEN_ADDRESS))
                .count(),
            1
        );
    }
    #[test]
    fn executor_replaces_the_legacy_withdrawal_queue_at_tsuki_v2() {
        let code = DOGEOS_CHIKYU.genesis.alloc[&L2_MESSAGE_QUEUE_ADDRESS]
            .code
            .clone()
            .unwrap();
        let legacy = AccountInfo {
            balance: U256::from(7),
            nonce: 3,
            code_hash: keccak256(&code),
            ..Default::default()
        };
        let expected_code = DOGEOS_MAINNET.genesis.alloc[&L2_MESSAGE_QUEUE_ADDRESS]
            .code
            .clone()
            .unwrap();
        let expected_hash = keccak256(&expected_code);
        let activation = dogeos_hardforks::CHIKYU_TSUKI_V2_TIMESTAMP;
        for (timestamp, spec, changed) in [
            (activation - 1, DOGEOS_CHIKYU.clone(), false),
            (activation, DOGEOS_CHIKYU.clone(), true),
            (activation + 12, DOGEOS_CHIKYU.clone(), true),
            (
                activation + 12,
                Arc::new(
                    dogeos_chainspec::DogeosChainSpecBuilder::dogeos_chikyu()
                        .with_fork(
                            DogeosHardfork::TsukiV2,
                            dogeos_hardforks::ForkCondition::Never,
                        )
                        .build(DOGEOS_CHIKYU.config),
                ),
                false,
            ),
            (
                activation - 1,
                Arc::new(
                    dogeos_chainspec::DogeosChainSpecBuilder::dogeos_chikyu()
                        .with_fork(
                            DogeosHardfork::TsukiV2,
                            dogeos_hardforks::ForkCondition::Timestamp(0),
                        )
                        .build(DOGEOS_CHIKYU.config),
                ),
                true,
            ),
        ] {
            let mut db = InMemoryDB::default();
            // No bytecode is installed: comparing the legacy hash must not load its runtime.
            db.insert_account_info(&L2_MESSAGE_QUEUE_ADDRESS, legacy.clone());
            db.insert_account_storage(
                &L2_MESSAGE_QUEUE_ADDRESS,
                &WITHDRAW_TRIE_ROOT_SLOT,
                &U256::from(0x51ec),
            );
            db.insert_account_storage(
                &L2_MESSAGE_QUEUE_ADDRESS,
                &crate::NEXT_MESSAGE_INDEX_SLOT,
                &U256::from(1173),
            );
            let mut environment = env(DogeOSSpecId::TSUKI_V2);
            environment.block_env.timestamp = U256::from(timestamp);
            let evm = ScrollEvmFactory.create_evm(db, environment);
            let mut executor = ScrollBlockExecutor::new(
                evm,
                ScrollBlockExecutionCtx::default(),
                spec,
                ScrollRethReceiptBuilder,
            );
            let (updates, hook) = recording_hook();
            executor.set_state_hook(hook);
            executor.apply_pre_execution_changes().unwrap();
            assert_eq!(
                updates
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|keys| keys.contains(&L2_MESSAGE_QUEUE_ADDRESS)),
                changed
            );
            let info = executor
                .evm
                .state_db_mut()
                .get_account(&L2_MESSAGE_QUEUE_ADDRESS)
                .unwrap()
                .unwrap();
            assert_eq!(
                info.code_hash,
                if changed {
                    expected_hash
                } else {
                    legacy.code_hash
                }
            );
            assert_eq!((info.balance, info.nonce), (legacy.balance, legacy.nonce));
            assert_eq!(
                executor
                    .evm
                    .state_db_mut()
                    .get_storage(&L2_MESSAGE_QUEUE_ADDRESS, &WITHDRAW_TRIE_ROOT_SLOT)
                    .unwrap(),
                U256::from(0x51ec)
            );
            if changed {
                let bundle = core::mem::take(&mut executor.state).into_bundle();
                assert_eq!(
                    bundle.contracts[&expected_hash].original_bytes(),
                    expected_code
                );
                let (_, revert) = bundle.reverts[0]
                    .iter()
                    .find(|(address, _)| *address == L2_MESSAGE_QUEUE_ADDRESS)
                    .unwrap();
                assert_eq!(revert.account, AccountInfoRevert::RevertTo(legacy.clone()));
                assert!(!revert.wipe_storage);
                assert!(!bundle.state[&L2_MESSAGE_QUEUE_ADDRESS].was_destroyed());
                let record = record_witness_targets(executor.evm.inner().overlay_db());
                assert!(
                    record
                        .hashed_state
                        .accounts
                        .contains_key(&keccak256(L2_MESSAGE_QUEUE_ADDRESS))
                );
                let (updates, hook) = recording_hook();
                executor.set_state_hook(hook);
                executor.apply_pre_execution_changes().unwrap();
                assert!(updates.lock().unwrap().is_empty());
            }
        }
    }
    #[test]
    fn clearing_executor_state_hook_drops_previous_hook_once() {
        struct DropCounter(Arc<AtomicUsize>);
        impl Drop for DropCounter {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
        let mut executor = executor();
        let drops = Arc::new(AtomicUsize::new(0));
        let guard = DropCounter(Arc::clone(&drops));
        executor.set_state_hook(move |_| {
            let _ = &guard;
        });
        assert_eq!(drops.load(Ordering::Relaxed), 0);
        executor.clear_state_hook();
        assert_eq!(drops.load(Ordering::Relaxed), 1);
        drop(executor);
        assert_eq!(drops.load(Ordering::Relaxed), 1);
    }

    struct RecordedWitness {
        hashed_state: reth_trie_common::HashedPostState,
        keys: Vec<Bytes>,
    }

    // Capture the targets supplied to the proof provider by the public witness API. This keeps
    // the account/slot/preimage regressions independent of ExecutionWitnessRecord's internals.
    fn record_witness_targets<DB>(state: &evm2::evm::CacheDB<DB>) -> RecordedWitness {
        #[derive(Default)]
        struct ProofTargets(Mutex<Option<HashedPostState>>);

        impl HashedPostStateProvider for ProofTargets {
            fn hashed_post_state(&self, state: &BundleState) -> ProviderResult<HashedPostState> {
                Ok(HashedPostState::from_bundle_state::<
                    reth_trie_common::KeccakKeyHasher,
                >(&state.state))
            }
        }
        impl reth_storage_api::AccountReader for ProofTargets {
            fn basic_account(
                &self,
                _: &Address,
            ) -> ProviderResult<Option<reth_primitives_traits::Account>> {
                Ok(None)
            }
        }
        impl StateProofProvider for ProofTargets {
            fn proof(&self, _: Address, _: &[B256]) -> ProviderResult<AccountProof> {
                Err(ProviderError::UnsupportedProvider)
            }
            fn multiproof_v2(
                &self,
                _: MultiProofTargetsV2,
                _: bool,
            ) -> ProviderResult<DecodedMultiProofV2> {
                Err(ProviderError::UnsupportedProvider)
            }
            fn witness(
                &self,
                target: HashedPostState,
                mode: ExecutionWitnessMode,
            ) -> ProviderResult<Vec<Bytes>> {
                assert_eq!(mode, ExecutionWitnessMode::Legacy);
                *self.0.lock().unwrap() = Some(target);
                Ok(Vec::new())
            }
        }

        let provider = ProofTargets::default();
        let witness = ExecutionWitnessRecord::new(state)
            .into_execution_witness_without_headers(&provider, ExecutionWitnessMode::Legacy)
            .unwrap();
        RecordedWitness {
            hashed_state: provider
                .0
                .into_inner()
                .unwrap()
                .expect("witness targets were supplied"),
            keys: witness.keys,
        }
    }

    /// The slot-101 read has to reach the state an execution witness is recorded from, or
    /// `debug_executionWitness` will not carry the proof the guest needs.
    ///
    /// Returns the recorded witness for the block's pre-execution state.
    fn witness_after_pre_execution(overhead: Option<u64>) -> RecordedWitness {
        let mut evm = empty_state_evm();
        if let Some(overhead) = overhead {
            let address = DOGEOS_MAINNET.config.l1_config.l2_system_config_address;
            let db = evm.inner_mut().overlay_db_mut();
            db.insert_account_info(&address, AccountInfo::default());
            db.insert_account_storage(&address, &U256::from(101), &U256::from(overhead));
        }
        let mut executor = ScrollBlockExecutor::new(
            evm,
            ScrollBlockExecutionCtx::default(),
            DOGEOS_MAINNET.clone(),
            ScrollRethReceiptBuilder,
        );
        executor.apply_pre_execution_changes().unwrap();
        record_witness_targets(executor.evm.inner().overlay_db())
    }

    #[test]
    fn the_witness_carries_the_system_config_slot() {
        let system_config = DOGEOS_MAINNET.config.l1_config.l2_system_config_address;
        let hashed_address = alloy_primitives::keccak256(system_config);
        let hashed_slot = alloy_primitives::keccak256(B256::from(U256::from(101)));

        let record = witness_after_pre_execution(Some(15_680_001));
        assert!(
            record
                .hashed_state
                .accounts
                .get(&hashed_address)
                .is_some_and(Option::is_some),
            "the witness does not carry the system config account"
        );
        assert!(
            record
                .hashed_state
                .storages
                .get(&hashed_address)
                .is_some_and(|storage| storage.storage.contains_key(&hashed_slot)),
            "the witness does not carry slot 101"
        );
        // The preimages a stateless verifier needs to re-derive both hashed keys.
        assert!(record.keys.contains(&system_config.to_vec().into()));
        assert!(record.keys.contains(&B256::from(U256::from(101)).into()));
    }

    /// Mainnet genesis does not allocate the system config contract, so the common case is an
    /// account that is not there. An absence still has to be proven, not assumed: the witness
    /// must target the account's path in the state trie so a stateless verifier can check that
    /// nothing is there and fall back to the default overhead.
    #[test]
    fn the_witness_proves_an_absent_system_config_account() {
        let system_config = DOGEOS_MAINNET.config.l1_config.l2_system_config_address;
        let hashed_address = alloy_primitives::keccak256(system_config);

        let record = witness_after_pre_execution(None);
        let account = record
            .hashed_state
            .accounts
            .get(&hashed_address)
            .expect("the witness does not target the system config account");
        assert!(
            account.is_none(),
            "the account should be absent in this fixture"
        );
        // The multiproof is taken over the hashed-state targets, so targeting the account is
        // what makes its absence provable.
    }
}
