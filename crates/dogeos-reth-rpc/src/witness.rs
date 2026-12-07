use alloy_consensus::BlockHeader;
use alloy_eips::BlockNumberOrTag;
use alloy_primitives::B256;
use alloy_rlp::Encodable;
use alloy_rpc_types_debug::ExecutionWitness;
use dogeos_hardforks::DogeosHardforks;
use dogeos_reth_evm::LoadMessageQueueWitnessState;
use jsonrpsee::{RpcModule, types::ErrorObjectOwned};
use reth_chainspec::ChainSpecProvider;
use reth_evm::witness::ExecutionWitnessRecord;
use reth_evm::{ConfigureEvm, execute::Executor};
use reth_execution_types::BundleSource;
use reth_primitives_traits::RecoveredBlock;
use reth_rpc::DebugApi;
use reth_rpc_eth_api::{RpcNodeCore, helpers::TraceExt};
use reth_rpc_eth_types::EthApiError;
use reth_storage_api::{HeaderProvider, ProviderBlock};
use std::sync::Arc;

/// Scroll-aware execution witness implementation that replaces Reth's generic debug methods.
#[derive(Clone, Debug)]
pub struct DogeosDebugWitnessApi<Eth: RpcNodeCore> {
    inner: DebugApi<Eth>,
}

impl<Eth: RpcNodeCore> DogeosDebugWitnessApi<Eth> {
    pub const fn new(inner: DebugApi<Eth>) -> Self {
        Self { inner }
    }

    pub const fn inner(&self) -> &DebugApi<Eth> {
        &self.inner
    }

    /// Builds the two Scroll-aware debug methods for installation into configured transports.
    pub fn into_rpc(self) -> Result<RpcModule<Self>, jsonrpsee::core::RegisterMethodError>
    where
        Self: Clone + Send + Sync + 'static,
        Eth: TraceExt + Send + Sync + 'static,
        Eth::Provider: ChainSpecProvider<ChainSpec: DogeosHardforks> + HeaderProvider,
        Eth::Error: Into<ErrorObjectOwned>,
    {
        let mut module = RpcModule::new(self);
        module.register_async_method(
            "debug_executionWitnessByBlockHash",
            |params, api, _| async move {
                let hash = params.one::<B256>()?;
                api.execution_witness_by_block_hash(hash)
                    .await
                    .map_err(Into::into)
            },
        )?;
        module.register_async_method("debug_executionWitness", |params, api, _| async move {
            let block = params.one::<BlockNumberOrTag>()?;
            api.execution_witness(block).await.map_err(Into::into)
        })?;
        Ok(module)
    }
}

impl<Eth> DogeosDebugWitnessApi<Eth>
where
    Eth: TraceExt,
    Eth::Provider: ChainSpecProvider<ChainSpec: DogeosHardforks> + HeaderProvider,
{
    pub async fn execution_witness_by_block_hash(
        &self,
        hash: B256,
    ) -> Result<ExecutionWitness, Eth::Error> {
        let block = self
            .inner
            .eth_api()
            .recovered_block(hash.into())
            .await?
            .ok_or(EthApiError::HeaderNotFound(hash.into()))?;
        self.execution_witness_for_block(block).await
    }

    pub async fn execution_witness(
        &self,
        block: BlockNumberOrTag,
    ) -> Result<ExecutionWitness, Eth::Error> {
        let recovered = self
            .inner
            .eth_api()
            .recovered_block(block.into())
            .await?
            .ok_or(EthApiError::HeaderNotFound(block.into()))?;
        self.execution_witness_for_block(recovered).await
    }

    pub async fn execution_witness_for_block(
        &self,
        block: Arc<RecoveredBlock<ProviderBlock<Eth::Provider>>>,
    ) -> Result<ExecutionWitness, Eth::Error> {
        let block_number = block.header().number();
        let include_next_message_index = self
            .inner
            .provider()
            .chain_spec()
            .is_tsuki_active_at_timestamp(block.timestamp());

        let (mut witness, lowest_block_number) = self
            .inner
            .eth_api()
            .spawn_with_state_at_block(block.parent_hash(), move |eth_api, mut db| {
                let mut executor = eth_api.evm_config().executor(&mut db);
                executor
                    .execute_one(&block)
                    .map_err(|error| EthApiError::Internal(error.into()))?;
                let output = executor.into_state();
                // Legacy witnesses include accepted writes as well as database reads.
                db.commit_source(&BundleSource(&output));
                let mut state = db;
                state
                    .load_message_queue_witness_state(include_next_message_index)
                    .map_err(EthApiError::from)?;

                let lowest_block_number = state
                    .cache
                    .block_hashes
                    .keys()
                    .map(|number| number.saturating_to::<u64>())
                    .min();
                let witness = ExecutionWitnessRecord::new(&state)
                    .into_execution_witness_without_headers::<reth_storage_api::StateProviderBox>(
                        &state.db.inner().0.0,
                        reth_trie_common::ExecutionWitnessMode::Legacy,
                    )
                    .map_err(EthApiError::from)?;
                Ok((witness, lowest_block_number))
            })
            .await?;

        let smallest = lowest_block_number.unwrap_or_else(|| block_number.saturating_sub(1));
        witness.headers = self
            .inner
            .provider()
            .headers_range(smallest..block_number)
            .map_err(EthApiError::from)?
            .into_iter()
            .map(|header| {
                let mut encoded = Vec::new();
                header.encode(&mut encoded);
                encoded.into()
            })
            .collect();
        Ok(witness)
    }
}
