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
pub use l1::RethL1BlockInfo;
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

use alloy_evm::{Database, Evm, EvmEnv, EvmFactory, precompiles::PrecompilesMap};
use alloy_primitives::{Address, Bytes};
use core::{
    fmt,
    ops::{Deref, DerefMut},
};
use revm::{
    Context, ExecuteEvm, InspectEvm, Inspector, SystemCallEvm,
    context::{BlockEnv, ContextSetters, TxEnv, result::HaltReason},
    context_interface::result::{EVMError, ResultAndState},
    handler::{EthFrame, PrecompileProvider, SystemCallTx},
    inspector::{InspectorHandler, NoOpInspector},
    interpreter::{InterpreterResult, interpreter::EthInterpreter},
};
use revm_scroll::{
    ScrollSpecId,
    builder::{DefaultScrollContext, ScrollBuilder, ScrollCfgExt, ScrollContext},
    instructions::ScrollInstructions,
    precompile::ScrollPrecompileProvider,
};

/// Re-export `TX_L1_FEE_PRECISION_U256` from `revm-scroll` for convenience.
pub use revm_scroll::l1block::TX_L1_FEE_PRECISION_U256;

/// Scroll EVM implementation.
#[allow(missing_debug_implementations)]
pub struct ScrollEvm<DB: Database, I, P = ScrollPrecompileProvider> {
    inner: revm_scroll::ScrollEvm<
        ScrollContext<DB>,
        I,
        ScrollInstructions<EthInterpreter, ScrollContext<DB>>,
        P,
    >,
    inspect: bool,
}

impl<DB: Database, I, P> ScrollEvm<DB, I, P> {
    /// Creates a new instance of [`ScrollEvm`].
    pub const fn new(
        inner: revm_scroll::ScrollEvm<
            ScrollContext<DB>,
            I,
            ScrollInstructions<EthInterpreter, ScrollContext<DB>>,
            P,
        >,
        inspect: bool,
    ) -> Self {
        Self { inner, inspect }
    }

    /// Provides a reference to the EVM context.
    pub const fn ctx(&self) -> &ScrollContext<DB> {
        &self.inner.0.ctx
    }

    /// Provides a mutable reference to the EVM context.
    pub const fn ctx_mut(&mut self) -> &mut ScrollContext<DB> {
        &mut self.inner.0.ctx
    }
}

impl<DB: Database, I, P> Deref for ScrollEvm<DB, I, P> {
    type Target = ScrollContext<DB>;

    #[inline]
    fn deref(&self) -> &Self::Target {
        self.ctx()
    }
}

impl<DB: Database, I, P> DerefMut for ScrollEvm<DB, I, P> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.ctx_mut()
    }
}

impl<DB, I, P> Evm for ScrollEvm<DB, I, P>
where
    DB: Database,
    I: Inspector<ScrollContext<DB>>,
    P: PrecompileProvider<ScrollContext<DB>, Output = InterpreterResult>,
{
    type DB = DB;
    type Tx = ScrollTransactionIntoTxEnv<TxEnv>;
    type Error = EVMError<DB::Error>;
    type HaltReason = HaltReason;
    type Spec = ScrollSpecId;
    type BlockEnv = BlockEnv;
    type Precompiles = P;
    type Inspector = I;

    fn block(&self) -> &Self::BlockEnv {
        &self.block
    }

    fn cfg_env(&self) -> &revm::context::CfgEnv<Self::Spec> {
        &self.cfg
    }

    fn chain_id(&self) -> u64 {
        self.cfg.chain_id
    }

    fn transact_raw(
        &mut self,
        tx: Self::Tx,
    ) -> Result<ResultAndState<Self::HaltReason>, Self::Error> {
        if self.inspect {
            self.inner.inspect_tx(tx.into())
        } else {
            self.inner.transact(tx.into())
        }
    }

    fn transact_system_call(
        &mut self,
        caller: Address,
        contract: Address,
        data: Bytes,
    ) -> Result<ResultAndState<Self::HaltReason>, Self::Error> {
        if self.inspect {
            self.inner
                .0
                .ctx
                .set_tx(revm_scroll::ScrollTransaction::new_system_tx_with_caller(
                    caller, contract, data,
                ));
            let result = revm_scroll::handler::ScrollHandler::<
                _,
                EVMError<DB::Error>,
                EthFrame<EthInterpreter>,
            >::new()
            .inspect_run_system_call(&mut self.inner)?;
            let state = self.inner.finalize();
            Ok(ResultAndState { result, state })
        } else {
            self.inner.system_call_with_caller(caller, contract, data)
        }
    }

    fn db_mut(&mut self) -> &mut Self::DB {
        &mut self.journaled_state.database
    }

    fn finish(self) -> (Self::DB, EvmEnv<Self::Spec>)
    where
        Self: Sized,
    {
        let Context {
            block: block_env,
            cfg: cfg_env,
            journaled_state,
            ..
        } = self.inner.0.ctx;

        (journaled_state.database, EvmEnv { block_env, cfg_env })
    }

    fn set_inspector_enabled(&mut self, enabled: bool) {
        self.inspect = enabled;
    }

    fn precompiles(&self) -> &Self::Precompiles {
        &self.inner.0.precompiles
    }

    fn precompiles_mut(&mut self) -> &mut Self::Precompiles {
        &mut self.inner.0.precompiles
    }

    fn inspector(&self) -> &Self::Inspector {
        &self.inner.0.inspector
    }

    fn inspector_mut(&mut self) -> &mut Self::Inspector {
        &mut self.inner.0.inspector
    }

    fn components(&self) -> (&Self::DB, &Self::Inspector, &Self::Precompiles) {
        (
            &self.inner.0.ctx.journaled_state.database,
            &self.inner.0.inspector,
            &self.inner.0.precompiles,
        )
    }

    fn components_mut(&mut self) -> (&mut Self::DB, &mut Self::Inspector, &mut Self::Precompiles) {
        (
            &mut self.inner.0.ctx.journaled_state.database,
            &mut self.inner.0.inspector,
            &mut self.inner.0.precompiles,
        )
    }
}

/// Factory producing [`ScrollEvm`]s.
#[derive(Debug, Default, Clone, Copy)]
#[non_exhaustive]
pub struct ScrollEvmFactory<P = ScrollDefaultPrecompilesFactory> {
    _precompiles_factory: core::marker::PhantomData<P>,
}

impl<P: ScrollPrecompilesFactory> EvmFactory for ScrollEvmFactory<P> {
    type Evm<DB: Database, I: Inspector<ScrollContext<DB>>> = ScrollEvm<DB, I, Self::Precompiles>;
    type Context<DB: Database> = ScrollContext<DB>;
    type Tx = ScrollTransactionIntoTxEnv<TxEnv>;
    type Error<DBError: revm::database_interface::DBErrorMarker> = EVMError<DBError>;
    type HaltReason = HaltReason;
    type Spec = ScrollSpecId;
    type BlockEnv = BlockEnv;
    type Precompiles = PrecompilesMap;

    fn create_evm<DB: Database>(
        &self,
        db: DB,
        input: EvmEnv<ScrollSpecId>,
    ) -> Self::Evm<DB, NoOpInspector> {
        let mut cfg_env = input.cfg_env;
        let spec_id = cfg_env.spec;
        // `EvmEnv` can be constructed outside `ScrollEvmConfig`. Normalize the configuration at
        // the factory boundary so direct callers receive the gas parameters and transaction limits
        // associated with the requested Scroll fork as well.
        cfg_env.set_scroll_spec(spec_id);
        ScrollEvm {
            inner: Context::scroll()
                .with_db(db)
                .with_block(input.block_env)
                .with_cfg(cfg_env)
                .build_scroll_with_inspector(NoOpInspector {})
                .with_precompiles(P::with_spec(spec_id)),
            inspect: false,
        }
    }

    fn create_evm_with_inspector<DB: Database, I: Inspector<Self::Context<DB>>>(
        &self,
        db: DB,
        input: EvmEnv<ScrollSpecId>,
        inspector: I,
    ) -> Self::Evm<DB, I> {
        let mut cfg_env = input.cfg_env;
        let spec_id = cfg_env.spec;
        // Keep the inspected construction path semantically identical to `create_evm`.
        cfg_env.set_scroll_spec(spec_id);
        ScrollEvm {
            inner: Context::scroll()
                .with_db(db)
                .with_block(input.block_env)
                .with_cfg(cfg_env)
                .build_scroll_with_inspector(inspector)
                .with_precompiles(P::with_spec(spec_id)),
            inspect: true,
        }
    }
}

/// A factory trait for creating precompiles for Scroll EVM.
pub trait ScrollPrecompilesFactory: Default + fmt::Debug {
    /// Creates a new instance of precompiles for the given Scroll specification ID.
    fn with_spec(spec: ScrollSpecId) -> PrecompilesMap;
}

/// Default implementation of the Scroll precompiles factory.
#[derive(Default, Debug, Copy, Clone)]
pub struct ScrollDefaultPrecompilesFactory;

impl ScrollPrecompilesFactory for ScrollDefaultPrecompilesFactory {
    fn with_spec(spec_id: ScrollSpecId) -> PrecompilesMap {
        ScrollPrecompileProvider::new_with_spec(spec_id).into_precompiles_map()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use revm::{context::CfgEnv, database::EmptyDB, primitives::eip7825};

    #[test]
    fn factory_normalizes_directly_constructed_scroll_cfg() {
        let evm = ScrollEvmFactory::<ScrollDefaultPrecompilesFactory>::default().create_evm(
            EmptyDB::default(),
            EvmEnv::new(
                CfgEnv::new_with_spec(ScrollSpecId::TSUKI),
                BlockEnv::default(),
            ),
        );

        assert_eq!(
            evm.ctx().cfg.tx_gas_limit_cap,
            Some(eip7825::TX_GAS_LIMIT_CAP)
        );
        assert_eq!(evm.ctx().cfg.gas_params.tx_floor_cost_per_token(), 10);
    }
}
