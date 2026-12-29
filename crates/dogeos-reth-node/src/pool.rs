use crate::DogeosCompatibleNodeTypes;
use dogeos_chainspec::DogeosChainSpec;
use dogeos_reth_primitives::DogeosPrimitives;
use dogeos_reth_txpool::{
    CodeWitnessValidationConfig, DogeosL1FeeSnapshot, DogeosPoolMaintenance,
    DogeosPooledTransaction, DogeosTransactionPool, DogeosTransactionValidator,
    DogeosValidationExecutor, validate_code_witness,
};
use reth_chainspec::ChainSpecProvider;
use reth_evm::ConfigureEvm;
use reth_node_builder::{
    BuilderContext, FullNodeTypes,
    components::{PoolBuilder, PoolBuilderConfigOverrides},
};
use reth_primitives_traits::NodePrimitives;
use reth_provider::{CanonStateNotification, CanonStateNotifications, CanonStateSubscriptions};
use reth_storage_api::{BlockReaderIdExt, StateProviderFactory};
use reth_transaction_pool::{
    CoinbaseTipOrdering, PoolTransaction, TransactionPoolExt, TransactionValidationTaskExecutor,
    blobstore::DiskFileBlobStore,
};
use tokio::sync::{broadcast::error, oneshot};

#[derive(Clone, Copy)]
struct L1FeeRetryBackoff {
    initial: std::time::Duration,
    max: std::time::Duration,
}

const L1_FEE_RETRY_BACKOFF: L1FeeRetryBackoff = L1FeeRetryBackoff {
    initial: std::time::Duration::from_secs(1),
    max: std::time::Duration::from_secs(30),
};

#[cfg(test)]
const TEST_L1_FEE_RETRY_BACKOFF: L1FeeRetryBackoff = L1FeeRetryBackoff {
    initial: std::time::Duration::from_millis(10),
    max: std::time::Duration::from_millis(40),
};

async fn wait_for_l1_fee_retry(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

/// Maintains L1-fee state using subscribe → drain → reconcile → ready startup ordering.
///
/// Canonical notifications trigger immediate reconciliation. An unavailable cache is retried with
/// bounded exponential backoff so admission can recover even when no new block is published.
async fn run_dogeos_l1_fee_cache_maintenance<N, Refresh>(
    mut notifications: CanonStateNotifications<N>,
    mut refresh: Refresh,
    ready: oneshot::Sender<()>,
    retry_backoff: L1FeeRetryBackoff,
) where
    N: NodePrimitives,
    Refresh: FnMut() -> bool + Send + 'static,
{
    loop {
        match notifications.try_recv() {
            Ok(_) => {
                refresh();
            }
            Err(error::TryRecvError::Lagged(skipped)) => {
                tracing::warn!(
                    target: "reth::txpool",
                    skipped,
                    "DogeOS L1 fee canonical notifications lagged during startup; resynchronizing from latest"
                );
                notifications = notifications.resubscribe();
                refresh();
            }
            Err(error::TryRecvError::Empty) => break,
            Err(error::TryRecvError::Closed) => {
                tracing::warn!(
                    target: "reth::txpool",
                    "DogeOS L1 fee canonical notifications closed before startup reconciliation"
                );
                return;
            }
        }
    }

    // Close the subscribe-then-hydrate construction window before the pool can be returned.
    let mut available = refresh();
    if ready.send(()).is_err() {
        return;
    }

    let mut retry_delay = retry_backoff.initial;
    let mut retry_deadline = (!available).then(|| tokio::time::Instant::now() + retry_delay);

    loop {
        tokio::select! {
            result = notifications.recv() => {
                match result {
                    Ok(_) => {}
                    Err(error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(
                            target: "reth::txpool",
                            skipped,
                            "DogeOS L1 fee canonical notifications lagged; resynchronizing from latest"
                        );
                        // Subscribe first so a head published during the latest-state refresh remains
                        // queued for the next iteration instead of falling into another gap.
                        notifications = notifications.resubscribe();
                    }
                    Err(error::RecvError::Closed) => {
                        tracing::warn!(
                            target: "reth::txpool",
                            "DogeOS L1 fee canonical notifications closed; fee maintenance stopped"
                        );
                        return;
                    }
                }
                available = refresh();
                retry_delay = retry_backoff.initial;
                retry_deadline =
                    (!available).then(|| tokio::time::Instant::now() + retry_delay);
            }
            () = wait_for_l1_fee_retry(retry_deadline) => {
                available = refresh();
                if available {
                    retry_delay = retry_backoff.initial;
                    retry_deadline = None;
                } else {
                    retry_delay = retry_delay.saturating_mul(2).min(retry_backoff.max);
                    retry_deadline = Some(tokio::time::Instant::now() + retry_delay);
                }
            }
        }
    }
}

/// Returns Reth's txpool maintenance task with the pool behind [`DogeosPoolMaintenance`].
///
/// Audit 10008: upstream maintenance predicts the pending base fee without the L2 system-config
/// overhead or the protocol cap; the wrapper replaces it with the payload builder's fee.
fn dogeos_pool_maintenance_future<Client, P, St>(
    client: Client,
    pool: P,
    events: St,
    task_executor: reth_tasks::TaskExecutor,
    config: reth_transaction_pool::maintain::MaintainPoolConfig,
) -> futures::future::BoxFuture<'static, ()>
where
    Client: StateProviderFactory
        + BlockReaderIdExt<Header = <DogeosPrimitives as NodePrimitives>::BlockHeader>
        + ChainSpecProvider<ChainSpec = DogeosChainSpec>
        + Clone
        + Send
        + Sync
        + 'static,
    P: TransactionPoolExt<
            Transaction: PoolTransaction<
                Consensus = <DogeosPrimitives as NodePrimitives>::SignedTx,
            >,
            Block = <DogeosPrimitives as NodePrimitives>::Block,
        > + 'static,
    St: futures::Stream<Item = CanonStateNotification<DogeosPrimitives>> + Send + Unpin + 'static,
{
    reth_transaction_pool::maintain::maintain_transaction_pool_future(
        client.clone(),
        DogeosPoolMaintenance::new(pool, client),
        events,
        task_executor,
        config,
    )
}

/// Builds the DogeOS transaction pool and its canonical-chain maintenance tasks.
#[derive(Debug, Clone, Default)]
pub struct DogeosPoolBuilder {
    pub pool_config_overrides: PoolBuilderConfigOverrides,
    pub code_witness_config: CodeWitnessValidationConfig,
}

impl DogeosPoolBuilder {
    pub const fn with_code_witness_config(mut self, config: CodeWitnessValidationConfig) -> Self {
        self.code_witness_config = config;
        self
    }

    pub fn with_pool_config_overrides(mut self, overrides: PoolBuilderConfigOverrides) -> Self {
        self.pool_config_overrides = overrides;
        self
    }
}

impl<Node, Evm> PoolBuilder<Node, Evm> for DogeosPoolBuilder
where
    Node: FullNodeTypes<Types: DogeosCompatibleNodeTypes>,
    Evm: ConfigureEvm<Primitives = dogeos_reth_primitives::DogeosPrimitives> + Clone + 'static,
{
    type Pool =
        DogeosTransactionPool<Node::Provider, DiskFileBlobStore, DogeosPooledTransaction, Evm>;

    async fn build_pool(
        self,
        ctx: &BuilderContext<Node>,
        evm_config: Evm,
    ) -> eyre::Result<Self::Pool> {
        let data_dir = ctx.config().datadir();
        let blob_store = DiskFileBlobStore::open(data_dir.blobstore(), Default::default())?;
        let pool_config = self.pool_config_overrides.clone().apply(ctx.pool_config());
        let require_l1_data_gas_fee = !ctx.config().dev.dev;
        let additional_validation_tasks = self
            .pool_config_overrides
            .additional_validation_tasks
            .unwrap_or(ctx.config().txpool.additional_validation_tasks);
        if !require_l1_data_gas_fee {
            tracing::info!(
                target: "reth::txpool",
                "DogeOS sender DA checks disabled in development mode"
            );
        }
        let l1_fee_notifications =
            require_l1_data_gas_fee.then(|| ctx.provider().subscribe_to_canonical_state());
        let canonical_state_stream = ctx.provider().canonical_state_stream();

        let l1_fee_snapshot = require_l1_data_gas_fee
            .then(|| DogeosL1FeeSnapshot::load_latest(ctx.provider()))
            .transpose()?;

        let inner =
            TransactionValidationTaskExecutor::eth_builder(ctx.provider().clone(), evm_config)
                .no_eip4844()
                .kzg_settings(ctx.kzg_settings()?)
                .with_local_transactions_config(pool_config.local_transactions_config.clone())
                .with_max_tx_input_bytes(ctx.chain_spec().config.max_tx_payload_bytes_per_block)
                .build(blob_store.clone())
                .with_frame_validation();
        let validator = match l1_fee_snapshot {
            Some(snapshot) => DogeosTransactionValidator::new(inner, snapshot),
            None => DogeosTransactionValidator::disabled(inner),
        };
        let simulation_client = ctx.provider().clone();
        let simulation_evm = dogeos_reth_evm::ScrollEvmConfig::dogeos(ctx.chain_spec());
        let code_witness_config = self.code_witness_config;
        let validator = validator.with_admission_check(move |transaction| {
            validate_code_witness(
                &simulation_client,
                &simulation_evm,
                transaction,
                code_witness_config,
            )
            .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)
        });
        let validator = DogeosValidationExecutor::new(
            validator,
            code_witness_config.max_inflight,
            additional_validation_tasks,
        );

        if let Some(notifications) = l1_fee_notifications {
            let synchronizer = validator.clone();
            let (ready_tx, ready_rx) = oneshot::channel();
            ctx.task_executor().spawn_critical_blocking_task(
                "DogeOS L1 fee canonical state task",
                run_dogeos_l1_fee_cache_maintenance(
                    notifications,
                    move || synchronizer.validator().refresh_l1_fee_cache_from_latest(),
                    ready_tx,
                    L1_FEE_RETRY_BACKOFF,
                ),
            );
            ready_rx.await.map_err(|_| {
                eyre::eyre!(
                    "DogeOS L1 fee canonical state task stopped before startup reconciliation"
                )
            })?;
        }

        let pool = reth_transaction_pool::Pool::new(
            validator,
            CoinbaseTipOrdering::default(),
            blob_store,
            pool_config,
        );
        let transactions_path = data_dir.txpool_transactions();
        let backup_config =
            reth_transaction_pool::maintain::LocalTransactionBackupConfig::with_local_txs_backup(
                transactions_path,
            );
        ctx.task_executor()
            .spawn_critical_with_graceful_shutdown_signal("local transactions backup task", {
                let pool = pool.clone();
                move |shutdown| {
                    reth_transaction_pool::maintain::backup_local_transactions_task(
                        shutdown,
                        pool,
                        backup_config,
                    )
                }
            });

        ctx.task_executor().spawn_critical_task(
            "txpool maintenance task",
            dogeos_pool_maintenance_future(
                ctx.provider().clone(),
                pool.clone(),
                canonical_state_stream,
                ctx.task_executor().clone(),
                reth_transaction_pool::maintain::MaintainPoolConfig {
                    max_tx_lifetime: pool.config().max_queued_lifetime,
                    ..Default::default()
                },
            ),
        );
        tracing::info!(target: "reth::cli", "DogeOS transaction pool initialized");
        Ok(pool)
    }
}

#[cfg(test)]
mod tests {
    mod base_fee;
    use super::*;
    use crate::DogeosNodeTypes;
    use alloy_consensus::{Block, Signed, TxLegacy, transaction::Recovered};
    use alloy_eips::Encodable2718;
    use alloy_genesis::GenesisAccount;
    use alloy_primitives::{
        Address, B256, Bytes, Signature, TxKind, U256, keccak256, map::HashMap,
    };
    use dogeos_chainspec::{
        DOGEOS_CHIKYU, DOGEOS_DEV, DOGEOS_MAINNET, DogeosChainSpec, DogeosChainSpecBuilder,
    };
    use dogeos_evm2::DogeOSSpecId;
    use dogeos_hardforks::{DogeosHardfork, ForkCondition};
    use dogeos_reth_evm::ScrollEvmConfig;
    use dogeos_reth_primitives::{DogeosBlock, DogeosPrimitives, ScrollTransactionSigned};
    use dogeos_reth_txpool::{DogeosL1FeeError, DogeosPooledTransaction};
    use reth_chainspec::{ChainSpecProvider, EthChainSpec};
    use reth_db_common::init::init_genesis_with_settings;
    use reth_primitives_traits::{
        Block as _, RecoveredBlock, transaction::error::InvalidTransactionError,
    };
    use reth_provider::{
        BlockWriter, CanonStateNotification, Chain, ExecutionOutcome,
        providers::BlockchainProvider,
        test_utils::{
            ExtendedAccount, MockEthProvider, create_test_provider_factory_with_node_types,
        },
    };
    use reth_storage_api::{
        AccountReader, BlockReaderIdExt, StateProvider, StateProviderFactory, StorageSettings,
    };
    use reth_transaction_pool::{
        TransactionOrigin, TransactionPool, blobstore::InMemoryBlobStore,
        error::InvalidPoolTransactionError, maintain::MaintainPoolConfig,
        validate::EthTransactionValidatorBuilder,
    };
    use reth_trie_common::KeccakKeyHasher;
    use std::{collections::BTreeMap, sync::Arc, time::Duration};

    type NativeProvider = BlockchainProvider<
        reth_node_types::NodeTypesWithDBAdapter<
            DogeosNodeTypes,
            Arc<reth_db::test_utils::TempDatabase<reth_db::DatabaseEnv>>,
        >,
    >;
    type MockProvider = MockEthProvider<DogeosPrimitives, DogeosChainSpec>;
    type MockValidator =
        DogeosTransactionValidator<MockProvider, DogeosPooledTransaction, ScrollEvmConfig>;

    fn oracle_account(chain_spec: &DogeosChainSpec, l1_base_fee: U256) -> ExtendedAccount {
        use dogeos_evm2::l1block::{
            L1_BASE_FEE_SLOT, L1_COMMIT_SCALAR_SLOT, L1_GAS_PRICE_ORACLE_ADDRESS,
        };

        let genesis_account = chain_spec
            .genesis()
            .alloc
            .get(&L1_GAS_PRICE_ORACLE_ADDRESS)
            .unwrap();
        let mut storage = genesis_account
            .storage
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|(key, value)| (key, value.into()))
            .collect::<BTreeMap<_, _>>();
        storage.insert(B256::from(L1_BASE_FEE_SLOT), l1_base_fee);
        storage.insert(
            B256::from(L1_COMMIT_SCALAR_SLOT),
            U256::from(1_000_000_000_u64),
        );

        let mut account = ExtendedAccount::new(
            genesis_account.nonce.unwrap_or_default(),
            genesis_account.balance,
        )
        .extend_storage(storage);
        if let Some(code) = genesis_account.code.clone() {
            account = account.with_bytecode(code);
        }
        account
    }

    fn mock_provider(chain_spec: Arc<DogeosChainSpec>, sender: Address) -> MockProvider {
        use dogeos_evm2::l1block::L1_GAS_PRICE_ORACLE_ADDRESS;

        let provider = MockEthProvider::<DogeosPrimitives>::new()
            .with_chain_spec(chain_spec.as_ref().clone())
            .with_genesis_block();
        provider.add_account(sender, ExtendedAccount::new(0, U256::MAX));
        provider.add_account(
            L1_GAS_PRICE_ORACLE_ADDRESS,
            oracle_account(&chain_spec, U256::ZERO),
        );
        provider
    }

    fn mock_validator(provider: MockProvider) -> MockValidator {
        let snapshot = DogeosL1FeeSnapshot::load_latest(&provider).unwrap();
        let chain_spec = provider.chain_spec();
        let inner =
            EthTransactionValidatorBuilder::new(provider, ScrollEvmConfig::dogeos(chain_spec))
                .no_eip4844()
                .build(InMemoryBlobStore::default());
        DogeosTransactionValidator::new(inner, snapshot)
    }

    fn add_mock_head(
        provider: &MockProvider,
        chain_spec: &DogeosChainSpec,
        parent_hash: B256,
        number: u64,
        timestamp: u64,
        l1_base_fee: U256,
    ) -> CanonStateNotification<DogeosPrimitives> {
        use dogeos_evm2::l1block::L1_GAS_PRICE_ORACLE_ADDRESS;

        provider.add_account(
            L1_GAS_PRICE_ORACLE_ADDRESS,
            oracle_account(chain_spec, l1_base_fee),
        );
        let block: DogeosBlock = Block {
            header: alloy_consensus::Header {
                parent_hash,
                number,
                timestamp,
                gas_limit: 30_000_000,
                ..Default::default()
            },
            body: Default::default(),
        };
        let block = block.seal_slow();
        provider.add_block(block.hash(), block.clone().unseal());
        let recovered = RecoveredBlock::new_unhashed(block.unseal(), Vec::new());
        CanonStateNotification::Commit {
            new: Arc::new(Chain::new(
                [recovered],
                ExecutionOutcome::default(),
                BTreeMap::new(),
            )),
        }
    }

    fn rollup_fee_overflows(validator: &MockValidator, sender: Address, chain_id: u64) -> bool {
        matches!(
            validator
                .validate_one(
                    TransactionOrigin::External,
                    transaction(sender, chain_id, 0x55),
                )
                .as_invalid(),
            Some(InvalidPoolTransactionError::Consensus(
                InvalidTransactionError::GasUintOverflow
            ))
        )
    }

    fn transaction(sender: Address, chain_id: u64, hash_byte: u8) -> DogeosPooledTransaction {
        let signed: ScrollTransactionSigned = Signed::new_unchecked(
            TxLegacy {
                chain_id: Some(chain_id),
                gas_price: 1,
                gas_limit: 21_000,
                to: TxKind::Call(Address::ZERO),
                ..Default::default()
            },
            Signature::test_signature(),
            B256::repeat_byte(hash_byte),
        )
        .into();
        let encoded_length = signed.encode_2718_len();
        DogeosPooledTransaction::new(Recovered::new_unchecked(signed, sender), encoded_length)
    }

    fn initialize_native_v2(chain_spec: Arc<DogeosChainSpec>) -> NativeProvider {
        let factory = create_test_provider_factory_with_node_types::<DogeosNodeTypes>(Arc::clone(
            &chain_spec,
        ));
        init_genesis_with_settings(&factory, StorageSettings::v2()).unwrap();
        BlockchainProvider::new(factory).unwrap()
    }

    fn assert_fresh_native_v2_admission(chain_spec: Arc<DogeosChainSpec>, sender: Address) {
        let provider = initialize_native_v2(Arc::clone(&chain_spec));
        let snapshot = DogeosL1FeeSnapshot::load_latest(&provider).unwrap();
        assert_eq!(snapshot.head_hash(), chain_spec.genesis_hash());
        assert_eq!(snapshot.number(), 0);
        assert_eq!(snapshot.timestamp(), chain_spec.genesis().timestamp);

        let inner = EthTransactionValidatorBuilder::new(
            provider,
            ScrollEvmConfig::dogeos(Arc::clone(&chain_spec)),
        )
        .no_eip4844()
        .build(InMemoryBlobStore::default());
        let validator = DogeosTransactionValidator::new(inner, snapshot);

        assert!(
            validator
                .validate_one(
                    TransactionOrigin::External,
                    transaction(sender, chain_spec.chain().id(), 0x11),
                )
                .is_valid()
        );
    }

    #[tokio::test]
    async fn buffered_startup_head_is_reconciled_before_fee_cache_readiness() {
        let chain_spec = DOGEOS_CHIKYU.clone();
        let sender = Address::repeat_byte(0x41);
        let provider = mock_provider(Arc::clone(&chain_spec), sender);
        let validator = mock_validator(provider.clone());
        assert!(!rollup_fee_overflows(
            &validator,
            sender,
            chain_spec.chain().id()
        ));
        let (executor, _validation_task) = TransactionValidationTaskExecutor::new(validator);
        let (notifications_tx, notifications_rx) = tokio::sync::broadcast::channel(16);

        let genesis = provider.latest_header().unwrap().unwrap();
        let notification = add_mock_head(
            &provider,
            &chain_spec,
            genesis.hash(),
            1,
            genesis.timestamp + 1,
            U256::from(u64::MAX),
        );
        notifications_tx.send(notification).unwrap();

        let synchronizer = executor.clone();
        let (ready_tx, ready_rx) = oneshot::channel();
        let cache_task = tokio::spawn(run_dogeos_l1_fee_cache_maintenance(
            notifications_rx,
            move || synchronizer.validator().refresh_l1_fee_cache_from_latest(),
            ready_tx,
            TEST_L1_FEE_RETRY_BACKOFF,
        ));
        tokio::time::timeout(Duration::from_secs(1), ready_rx)
            .await
            .unwrap()
            .unwrap();

        assert!(rollup_fee_overflows(
            executor.validator(),
            sender,
            chain_spec.chain().id()
        ));
        cache_task.abort();
    }

    #[tokio::test]
    async fn unavailable_fee_cache_recovers_on_retry_without_a_new_head() {
        let chain_spec = DOGEOS_CHIKYU.clone();
        let sender = Address::repeat_byte(0x44);
        let provider = mock_provider(Arc::clone(&chain_spec), sender);
        let validator = mock_validator(provider.clone());
        let blocks = std::mem::take(&mut *provider.blocks.lock());
        let headers = std::mem::take(&mut *provider.headers.lock());
        let (executor, _validation_task) = TransactionValidationTaskExecutor::new(validator);
        let (_notifications_tx, notifications_rx) =
            tokio::sync::broadcast::channel::<CanonStateNotification<DogeosPrimitives>>(16);
        let synchronizer = executor.clone();
        let (ready_tx, ready_rx) = oneshot::channel();
        let cache_task = tokio::spawn(run_dogeos_l1_fee_cache_maintenance(
            notifications_rx,
            move || synchronizer.validator().refresh_l1_fee_cache_from_latest(),
            ready_tx,
            TEST_L1_FEE_RETRY_BACKOFF,
        ));
        ready_rx.await.unwrap();

        let unavailable = executor.validator().validate_one(
            TransactionOrigin::External,
            transaction(sender, chain_spec.chain().id(), 0x56),
        );
        let reth_transaction_pool::TransactionValidationOutcome::Error(_, error) = unavailable
        else {
            panic!("expected transient latest-header failure to block admission")
        };
        assert!(matches!(
            error.downcast_ref::<DogeosL1FeeError>(),
            Some(DogeosL1FeeError::CacheUnavailable { source })
                if matches!(source.as_ref(), DogeosL1FeeError::LatestHeaderRead { .. })
        ));

        *provider.blocks.lock() = blocks;
        *provider.headers.lock() = headers;
        tokio::time::timeout(Duration::from_secs(1), async {
            while !executor
                .validator()
                .validate_one(
                    TransactionOrigin::External,
                    transaction(sender, chain_spec.chain().id(), 0x57),
                )
                .is_valid()
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        cache_task.abort();
    }

    #[tokio::test]
    async fn closed_startup_channel_fails_readiness() {
        let (notifications_tx, notifications_rx) =
            tokio::sync::broadcast::channel::<CanonStateNotification<DogeosPrimitives>>(1);
        drop(notifications_tx);
        let (ready_tx, ready_rx) = oneshot::channel();
        let cache_task = tokio::spawn(run_dogeos_l1_fee_cache_maintenance(
            notifications_rx,
            || true,
            ready_tx,
            TEST_L1_FEE_RETRY_BACKOFF,
        ));

        assert!(
            tokio::time::timeout(Duration::from_secs(1), ready_rx)
                .await
                .unwrap()
                .is_err()
        );
        tokio::time::timeout(Duration::from_secs(1), cache_task)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn lagged_fee_notifications_resynchronize_from_latest_and_discard_backlog() {
        let chain_spec = DOGEOS_CHIKYU.clone();
        let sender = Address::repeat_byte(0x42);
        let provider = mock_provider(Arc::clone(&chain_spec), sender);
        let validator = mock_validator(provider.clone());
        let (executor, _validation_task) = TransactionValidationTaskExecutor::new(validator);
        let (notifications_tx, notifications_rx) = tokio::sync::broadcast::channel(1);
        let synchronizer = executor.clone();
        let provider_for_refresh = provider.clone();
        let chain_spec_for_refresh = Arc::clone(&chain_spec);
        let notifications_during_refresh = notifications_tx.clone();
        let mut refresh_count = 0;
        let (ready_tx, ready_rx) = oneshot::channel();
        let cache_task = tokio::spawn(run_dogeos_l1_fee_cache_maintenance(
            notifications_rx,
            move || {
                let available = synchronizer.validator().refresh_l1_fee_cache_from_latest();
                refresh_count += 1;
                if refresh_count == 2 {
                    let head = provider_for_refresh.latest_header().unwrap().unwrap();
                    let notification = add_mock_head(
                        &provider_for_refresh,
                        &chain_spec_for_refresh,
                        head.hash(),
                        2,
                        head.timestamp + 1,
                        U256::from(u64::MAX),
                    );
                    notifications_during_refresh.send(notification).unwrap();
                }
                available
            },
            ready_tx,
            TEST_L1_FEE_RETRY_BACKOFF,
        ));
        ready_rx.await.unwrap();

        let genesis = provider.latest_header().unwrap().unwrap();
        let notification = add_mock_head(
            &provider,
            &chain_spec,
            genesis.hash(),
            1,
            genesis.timestamp + 1,
            U256::from(1),
        );
        for _ in 0..3 {
            notifications_tx.send(notification.clone()).unwrap();
        }

        tokio::time::timeout(Duration::from_secs(1), async {
            while !rollup_fee_overflows(executor.validator(), sender, chain_spec.chain().id()) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        cache_task.abort();
    }

    #[tokio::test]
    async fn same_height_sibling_reorg_refreshes_fee_state() {
        let chain_spec = DOGEOS_CHIKYU.clone();
        let sender = Address::repeat_byte(0x45);
        let provider = mock_provider(Arc::clone(&chain_spec), sender);
        let validator = mock_validator(provider.clone());
        let (executor, _validation_task) = TransactionValidationTaskExecutor::new(validator);
        let (notifications_tx, notifications_rx) = tokio::sync::broadcast::channel(16);
        let synchronizer = executor.clone();
        let (ready_tx, ready_rx) = oneshot::channel();
        let cache_task = tokio::spawn(run_dogeos_l1_fee_cache_maintenance(
            notifications_rx,
            move || synchronizer.validator().refresh_l1_fee_cache_from_latest(),
            ready_tx,
            TEST_L1_FEE_RETRY_BACKOFF,
        ));
        ready_rx.await.unwrap();

        let genesis = provider.latest_header().unwrap().unwrap();
        let old_notification = add_mock_head(
            &provider,
            &chain_spec,
            genesis.hash(),
            1,
            genesis.timestamp + 1,
            U256::from(u64::MAX),
        );
        let CanonStateNotification::Commit { new: old } = old_notification else {
            unreachable!("helper always creates a commit")
        };
        let old_hash = old.tip().hash();
        notifications_tx
            .send(CanonStateNotification::Commit {
                new: Arc::clone(&old),
            })
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), async {
            while !rollup_fee_overflows(executor.validator(), sender, chain_spec.chain().id()) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        provider.headers.lock().remove(&old_hash);
        provider.blocks.lock().remove(&old_hash);
        let new_notification = add_mock_head(
            &provider,
            &chain_spec,
            genesis.hash(),
            1,
            genesis.timestamp + 2,
            U256::ONE,
        );
        let CanonStateNotification::Commit { new } = new_notification else {
            unreachable!("helper always creates a commit")
        };
        assert_ne!(old.tip().hash(), new.tip().hash());
        notifications_tx
            .send(CanonStateNotification::Reorg { old, new })
            .unwrap();

        tokio::time::timeout(Duration::from_secs(1), async {
            while !executor
                .validator()
                .validate_one(
                    TransactionOrigin::External,
                    transaction(sender, chain_spec.chain().id(), 0x58),
                )
                .is_valid()
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        cache_task.abort();
    }

    #[tokio::test]
    async fn deep_pool_commit_still_refreshes_fee_cache() {
        use futures::channel::mpsc;
        use reth_tasks::Runtime;

        let chain_spec = DOGEOS_CHIKYU.clone();
        let sender = Address::repeat_byte(0x43);
        let provider = mock_provider(Arc::clone(&chain_spec), sender);
        let validator = mock_validator(provider.clone());
        let (executor, _validation_task) = TransactionValidationTaskExecutor::new(validator);
        let (notifications_tx, notifications_rx) = tokio::sync::broadcast::channel(16);
        let synchronizer = executor.clone();
        let (ready_tx, ready_rx) = oneshot::channel();
        let cache_task = tokio::spawn(run_dogeos_l1_fee_cache_maintenance(
            notifications_rx,
            move || synchronizer.validator().refresh_l1_fee_cache_from_latest(),
            ready_tx,
            TEST_L1_FEE_RETRY_BACKOFF,
        ));
        ready_rx.await.unwrap();

        let pool = reth_transaction_pool::Pool::new(
            executor.clone(),
            CoinbaseTipOrdering::default(),
            InMemoryBlobStore::default(),
            Default::default(),
        );
        let (maintenance_tx, maintenance_rx) = mpsc::unbounded();
        let maintenance_task = tokio::spawn(
            reth_transaction_pool::maintain::maintain_transaction_pool_future(
                provider.clone(),
                pool.clone(),
                maintenance_rx,
                Runtime::test(),
                MaintainPoolConfig {
                    max_update_depth: 1,
                    ..Default::default()
                },
            ),
        );
        let genesis = provider.latest_header().unwrap().unwrap();
        tokio::time::timeout(Duration::from_secs(1), async {
            while pool.block_info().last_seen_block_hash != genesis.hash() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        let notification = add_mock_head(
            &provider,
            &chain_spec,
            genesis.hash(),
            65,
            genesis.timestamp + 65,
            U256::from(u64::MAX),
        );
        notifications_tx.send(notification.clone()).unwrap();
        maintenance_tx.unbounded_send(notification).unwrap();

        tokio::time::timeout(Duration::from_secs(1), async {
            while pool.block_info().last_seen_block_number != 65
                || !rollup_fee_overflows(executor.validator(), sender, chain_spec.chain().id())
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        maintenance_task.abort();
        cache_task.abort();
    }

    #[test]
    fn fee_cap_uses_the_hydrated_snapshot_timestamp_across_tsuki() {
        let sender = Address::repeat_byte(0x46);
        let activation = DOGEOS_CHIKYU.genesis().timestamp + 2;
        let chain_spec = Arc::new(
            DogeosChainSpecBuilder::dogeos_chikyu()
                .with_fork(DogeosHardfork::Tsuki, ForkCondition::Timestamp(activation))
                .build(DOGEOS_CHIKYU.config),
        );
        let provider = mock_provider(Arc::clone(&chain_spec), sender);
        let validator = mock_validator(provider.clone());
        let genesis = provider.latest_header().unwrap().unwrap();

        add_mock_head(
            &provider,
            &chain_spec,
            genesis.hash(),
            1,
            activation - 1,
            U256::from(u64::MAX),
        );
        assert!(validator.refresh_l1_fee_cache_from_latest());
        assert!(matches!(
            validator
                .validate_one(
                    TransactionOrigin::External,
                    transaction(sender, chain_spec.chain().id(), 0x31),
                )
                .as_invalid(),
            Some(InvalidPoolTransactionError::Consensus(
                InvalidTransactionError::GasUintOverflow
            ))
        ));
        let pre_tsuki_head = provider.latest_header().unwrap().unwrap();

        add_mock_head(
            &provider,
            &chain_spec,
            pre_tsuki_head.hash(),
            2,
            activation,
            U256::from(u64::MAX),
        );
        assert!(validator.refresh_l1_fee_cache_from_latest());
        assert!(
            validator
                .validate_one(
                    TransactionOrigin::External,
                    transaction(sender, chain_spec.chain().id(), 0x59),
                )
                .is_valid()
        );
    }

    #[test]
    fn fresh_feynman_native_v2_hydrates_before_first_validation() {
        let sender = Address::repeat_byte(0x11);
        let mut genesis = DOGEOS_CHIKYU.genesis().clone();
        genesis.alloc.insert(
            sender,
            GenesisAccount {
                balance: U256::MAX,
                ..Default::default()
            },
        );
        let chain_spec = Arc::new(
            DogeosChainSpecBuilder::dogeos_chikyu()
                .genesis(genesis)
                .build(DOGEOS_CHIKYU.config),
        );

        assert_fresh_native_v2_admission(chain_spec, sender);
    }

    #[test]
    fn fresh_tsuki_native_v2_hydrates_before_first_validation() {
        let sender = Address::repeat_byte(0x12);
        let mut genesis = DOGEOS_DEV.genesis().clone();
        genesis.alloc.insert(
            sender,
            GenesisAccount {
                balance: U256::MAX,
                ..Default::default()
            },
        );
        let chain_spec = Arc::new(
            DogeosChainSpecBuilder::dev()
                .genesis(genesis)
                .build(DOGEOS_DEV.config),
        );

        assert_fresh_native_v2_admission(chain_spec, sender);
    }

    #[test]
    fn native_v2_empty_code_sender_is_admitted_and_nonempty_code_is_rejected() {
        let empty_code_sender = Address::repeat_byte(0x21);
        let nonempty_code_sender = Address::repeat_byte(0x22);
        let nonempty_code = Bytes::from_static(&[0x00]);
        let mut genesis = DOGEOS_CHIKYU.genesis().clone();
        genesis.alloc.extend([
            (
                empty_code_sender,
                GenesisAccount {
                    balance: U256::MAX,
                    code: Some(Bytes::new()),
                    ..Default::default()
                },
            ),
            (
                nonempty_code_sender,
                GenesisAccount {
                    balance: U256::MAX,
                    code: Some(nonempty_code.clone()),
                    ..Default::default()
                },
            ),
        ]);
        let chain_spec = Arc::new(
            DogeosChainSpecBuilder::dogeos_chikyu()
                .genesis(genesis)
                .build(DOGEOS_CHIKYU.config),
        );
        let provider = initialize_native_v2(Arc::clone(&chain_spec));
        let state = provider.latest().unwrap();
        assert_eq!(
            state
                .basic_account(&empty_code_sender)
                .unwrap()
                .unwrap()
                .bytecode_hash,
            Some(alloy_consensus::constants::KECCAK_EMPTY)
        );
        assert_eq!(
            state
                .basic_account(&nonempty_code_sender)
                .unwrap()
                .unwrap()
                .bytecode_hash,
            Some(keccak256(&nonempty_code))
        );
        drop(state);

        let snapshot = DogeosL1FeeSnapshot::load_latest(&provider).unwrap();
        let inner = EthTransactionValidatorBuilder::new(
            provider,
            ScrollEvmConfig::dogeos(Arc::clone(&chain_spec)),
        )
        .no_eip4844()
        .build(InMemoryBlobStore::default());
        let validator = DogeosTransactionValidator::new(inner, snapshot);

        assert!(
            validator
                .validate_one(
                    TransactionOrigin::External,
                    transaction(empty_code_sender, chain_spec.chain().id(), 0x21),
                )
                .is_valid()
        );
        assert!(matches!(
            validator
                .validate_one(
                    TransactionOrigin::External,
                    transaction(nonempty_code_sender, chain_spec.chain().id(), 0x22),
                )
                .as_invalid(),
            Some(InvalidPoolTransactionError::Consensus(
                InvalidTransactionError::SignerAccountHasBytecode
            ))
        ));
    }

    const FRAME_SIGNING_KEY: B256 = B256::repeat_byte(1);

    fn frame_fixture(
        active: bool,
    ) -> (
        Arc<DogeosChainSpec>,
        alloy_consensus::TxEip8141,
        alloy_consensus::TxEip8141,
    ) {
        use alloy_consensus::TxEip8141;
        use alloy_eips::eip8141::{
            Frame, FrameLimits, FrameMode, SECP256K1_VERIFIER, TransactionFees,
        };
        use dogeos_evm2::l1block::{
            L1_BASE_FEE_SLOT, L1_COMMIT_SCALAR_SLOT, L1_GAS_PRICE_ORACLE_ADDRESS,
            TX_L1_FEE_PRECISION_U256,
        };
        use reth_primitives_traits::crypto::secp256k1::{recover_signer, sign_message};

        let sender = Address::repeat_byte(0xa0);
        let payer = Address::repeat_byte(0xb0);

        let mut genesis = DOGEOS_MAINNET.genesis().clone();
        for (address, scope, balance) in [
            (sender, 2, U256::ZERO),
            (payer, 1, U256::from(1_000_000_000_000_000_000u64)),
        ] {
            genesis.alloc.insert(
                address,
                GenesisAccount {
                    balance,
                    code: Some(Bytes::from(vec![0x60, scope, 0x5f, 0x5f, 0xaa])),
                    ..Default::default()
                },
            );
        }
        let account = recover_signer(
            &sign_message(FRAME_SIGNING_KEY, B256::ZERO).unwrap(),
            B256::ZERO,
        )
        .unwrap();
        genesis.alloc.insert(
            account,
            GenesisAccount {
                balance: U256::from(1_000_000_000_000_000_000u64),
                ..Default::default()
            },
        );
        let storage = genesis
            .alloc
            .get_mut(&L1_GAS_PRICE_ORACLE_ADDRESS)
            .unwrap()
            .storage
            .get_or_insert_default();
        storage.insert(L1_BASE_FEE_SLOT.into(), U256::ONE.into());
        storage.insert(
            L1_COMMIT_SCALAR_SLOT.into(),
            TX_L1_FEE_PRECISION_U256.into(),
        );
        let chain_spec = Arc::new(
            DogeosChainSpecBuilder::dogeos_mainnet()
                .genesis(genesis)
                .with_fork(
                    DogeosHardfork::Kasei,
                    if active {
                        ForkCondition::Timestamp(0)
                    } else {
                        ForkCondition::Never
                    },
                )
                .build(DOGEOS_MAINNET.config),
        );
        let frame = |address, flags| Frame {
            mode: FrameMode::Verify,
            target: address,
            flags,
            limits: FrameLimits {
                execution: 50_000,
                state: 0,
            },
            ..Default::default()
        };
        let payload = TxEip8141 {
            chain_id: chain_spec.chain().id(),
            sender,
            frames: vec![frame(sender.into(), 2), frame(payer.into(), 1)],
            fees: TransactionFees {
                max_fee: U256::from(1_000_000_000_000_000u64),
                max_priority_fee_per_gas: U256::ONE,
            },
            ..Default::default()
        };
        // Reserve the complete secp256k1 witness before signing. The two length
        // bytes, key, signing-hash sentinel and witness length are all committed.
        let mut data = vec![32, 32];
        data.extend_from_slice(account.into_word().as_slice());
        data.extend_from_slice(&[0; 32 + 65]);
        let mut self_paid = TxEip8141 {
            sender: account,
            frames: vec![
                Frame {
                    mode: FrameMode::Proof,
                    target: SECP256K1_VERIFIER.into(),
                    limits: FrameLimits {
                        execution: 3_100,
                        state: 0,
                    },
                    data: data.into(),
                    ..Default::default()
                },
                frame(account.into(), 3),
            ],
            ..payload.clone()
        };
        sign_frame(&mut self_paid);
        (chain_spec, payload, self_paid)
    }

    fn sign_frame(tx: &mut alloy_consensus::TxEip8141) {
        use alloy_eips::eip8141::MIN_PROOF_CLAIM_LENGTH;
        use reth_primitives_traits::crypto::secp256k1::sign_message;

        let signature = sign_message(FRAME_SIGNING_KEY, tx.signature_hash()).unwrap();
        let mut data = tx.frames[0].data.to_vec();
        let witness = &mut data[MIN_PROOF_CLAIM_LENGTH..];
        witness[0] = u8::from(signature.v());
        witness[1..33].copy_from_slice(&signature.r().to_be_bytes::<32>());
        witness[33..].copy_from_slice(&signature.s().to_be_bytes::<32>());
        tx.frames[0].data = data.into();
    }

    fn pooled_frame(tx: alloy_consensus::TxEip8141) -> DogeosPooledTransaction {
        let sender = tx.sender;
        let signed: ScrollTransactionSigned = tx.into();
        let len = signed.encode_2718_len();
        DogeosPooledTransaction::new(Recovered::new_unchecked(signed, sender), len)
    }

    #[tokio::test]
    async fn rpc_signer_reserves_and_fills_the_native_frame_proof() {
        use alloy_eips::eip8141::{Frame, FrameLimits, FrameMode, SECP256K1_VERIFIER};
        use dogeos_rpc_types::ScrollTransactionRequest;
        use evm2::{interpreter::GasTracker, precompiles::frame_verifiers};
        use reth_rpc::eth::DevSigner;

        let signers = DevSigner::from_mnemonic::<ScrollTransactionSigned, ScrollTransactionRequest>(
            "test test test test test test test test test test test junk",
            1,
        );
        let signer = &signers[0];
        let sender = signer.accounts()[0];
        let mut claim = vec![32, 32];
        claim.extend_from_slice(sender.into_word().as_slice());
        claim.extend_from_slice(B256::ZERO.as_slice());
        let request = alloy_rpc_types_eth::TransactionRequest {
            from: Some(sender),
            chain_id: Some(20),
            nonce: Some(0),
            max_fee: Some(U256::from(100_000)),
            max_priority_fee_per_gas: Some(0),
            frames: Some(vec![
                Frame {
                    mode: FrameMode::Proof,
                    target: SECP256K1_VERIFIER.into(),
                    limits: FrameLimits {
                        execution: 3_100,
                        state: 0,
                    },
                    data: claim.into(),
                    ..Default::default()
                }
                .into(),
            ]),
            ..Default::default()
        };
        let signed = signer
            .sign_transaction(request.into(), &sender)
            .await
            .unwrap();
        let frame = signed.as_eip8141().unwrap();
        let mut input = frame.frames[0].data.to_vec();
        input[34..66].copy_from_slice(frame.signature_hash().as_slice());
        let mut gas = GasTracker::new_isolated(frame_verifiers::SECP256K1_GAS, 0);
        frame_verifiers::secp256k1(&input, &mut gas).unwrap();
        let supplied = signer
            .sign_transaction(signed.clone().into(), &sender)
            .await
            .unwrap();
        assert_eq!(supplied, signed);
    }

    #[test]
    fn kasei_public_pool_requires_sender_paid_frames_and_reserves_da() {
        use reth_transaction_pool::error::Eip8141PoolTransactionError;

        for active in [false, true] {
            let (chain_spec, sponsored, mut payload) = frame_fixture(active);
            let provider = initialize_native_v2(Arc::clone(&chain_spec));
            let snapshot = DogeosL1FeeSnapshot::load_latest(&provider).unwrap();
            let evm_config = ScrollEvmConfig::dogeos(Arc::clone(&chain_spec));
            let inner = EthTransactionValidatorBuilder::new(provider.clone(), evm_config.clone())
                .no_eip4844()
                .build(InMemoryBlobStore::default())
                .with_frame_validation();
            let validator = DogeosTransactionValidator::new(inner, snapshot);
            let rejected =
                validator.validate_one(TransactionOrigin::External, pooled_frame(sponsored));
            if active {
                assert!(
                    matches!(
                        rejected.as_invalid(),
                        Some(InvalidPoolTransactionError::Eip8141(
                            Eip8141PoolTransactionError::PublicMempoolPolicy(
                                "unrecognized validation prefix"
                            )
                        ))
                    ),
                    "sponsored prefix must fail public admission: {rejected:?}"
                );
            } else {
                assert!(!rejected.is_valid());
            }
            let outcome =
                validator.validate_one(TransactionOrigin::External, pooled_frame(payload.clone()));
            if !active {
                assert!(!outcome.is_valid());
                continue;
            }
            assert!(
                outcome.is_valid(),
                "sender-paid frame must enter pool: {outcome:?}"
            );
            let valid = outcome.as_valid_transaction().unwrap();
            let metadata = valid.transaction().frame_validation().unwrap();
            assert_eq!(metadata.payer, payload.sender);
            assert_eq!(
                metadata.sender_balance,
                U256::from(1_000_000_000_000_000_000u64)
            );
            assert_eq!(metadata.max_cost, payload.fees.max_fee);
            assert_eq!(*valid.transaction().cost(), payload.fees.max_fee);
            assert_eq!(*valid.transaction().hash(), payload.trie_hash());
            assert_eq!(*valid.transaction().rpc_hash(), payload.signature_hash());
            validate_code_witness(
                &provider,
                &evm_config,
                valid.transaction(),
                Default::default(),
            )
            .unwrap();

            let mut tampered = payload.clone();
            let mut data = tampered.frames[0].data.to_vec();
            *data.last_mut().unwrap() ^= 1;
            tampered.frames[0].data = data.into();
            assert_eq!(tampered.signature_hash(), payload.signature_hash());
            assert_ne!(tampered.trie_hash(), payload.trie_hash());
            let rejected =
                validator.validate_one(TransactionOrigin::External, pooled_frame(tampered));
            assert!(
                matches!(
                    rejected.as_invalid(),
                    Some(InvalidPoolTransactionError::Eip8141(
                        Eip8141PoolTransactionError::ProofFailed
                    ))
                ),
                "a corrupted native proof must be classified as a bad transaction: {rejected:?}"
            );

            payload.fees.max_fee = U256::ZERO;
            sign_frame(&mut payload);
            assert!(
                !validator
                    .validate_one(TransactionOrigin::External, pooled_frame(payload.clone()))
                    .is_valid()
            );
            payload.fees.max_fee = U256::from(1_000_000_000_000_000u64);
            payload.blob_versioned_hashes = vec![B256::repeat_byte(1)];
            sign_frame(&mut payload);
            assert!(matches!(
                validator
                    .validate_one(TransactionOrigin::External, pooled_frame(payload))
                    .as_invalid(),
                Some(InvalidPoolTransactionError::Consensus(
                    InvalidTransactionError::Eip4844Disabled
                ))
            ));
        }
    }

    #[test]
    fn pool_matches_execution_transaction_rules() {
        // Chikyu's genesis head executes at Feynman, the oldest spec DogeOS runs.
        assert_pool_matches_execution_transaction_rules(
            &DOGEOS_CHIKYU,
            DogeosChainSpecBuilder::dogeos_chikyu(),
            DogeOSSpecId::FEYNMAN,
        );
    }

    #[test]
    fn mainnet_pool_matches_execution_transaction_rules() {
        // Mainnet executes every block at TsukiV2.
        assert_pool_matches_execution_transaction_rules(
            &DOGEOS_MAINNET,
            DogeosChainSpecBuilder::dogeos_mainnet(),
            DogeOSSpecId::TSUKI_V2,
        );
    }

    /// On `base`'s genesis head, whose next block executes at `spec`, checks that the pool and
    /// the EVM draw the same lines for EIP-7702 admission and intrinsic gas, delegated senders,
    /// the EIP-7623 floor, the EIP-7825 gas-limit cap (only from Tsuki) and the EIP-3860
    /// initcode limit.
    fn assert_pool_matches_execution_transaction_rules(
        base: &DogeosChainSpec,
        builder: DogeosChainSpecBuilder,
        spec: DogeOSSpecId,
    ) {
        use alloy_consensus::TxEip7702;
        use alloy_eips::eip7702::{Authorization, SignedAuthorization};
        use evm2::bytecode::Bytecode;
        use reth_chainspec::EthereumHardforks;
        use reth_transaction_pool::error::Eip7702PoolTransactionError;

        let sender = Address::repeat_byte(0x23);
        let delegated_sender = Address::repeat_byte(0x24);
        let delegate = Address::repeat_byte(0x25);
        let contract_sender = Address::repeat_byte(0x26);
        let funded = |code: Option<Bytes>| GenesisAccount {
            balance: U256::MAX,
            code,
            ..Default::default()
        };
        let mut genesis = base.genesis().clone();
        // Keep the block gas limit above the EIP-7825 cap so it does not mask the cap checks.
        genesis.gas_limit = genesis.gas_limit.max(30_000_000);
        genesis.alloc.extend([
            (sender, funded(None)),
            (
                delegated_sender,
                funded(Some(Bytecode::new_eip7702(delegate).original_bytes())),
            ),
            // PUSH1 0: ordinary contract code, not an EIP-7702 delegation.
            (
                contract_sender,
                funded(Some(Bytes::from_static(&[0x60, 0x00]))),
            ),
        ]);
        let chain_spec = Arc::new(builder.genesis(genesis).build(base.config));
        // The pool enables these rules itself; Ethereum Prague stays unscheduled.
        assert!(!chain_spec.is_prague_active_at_timestamp(u64::MAX));
        assert_eq!(
            ScrollEvmConfig::dogeos(Arc::clone(&chain_spec))
                .spec_id_at_timestamp_and_number(chain_spec.genesis_timestamp() + 1, 1),
            spec
        );
        let chain_id = chain_spec.chain().id();
        let provider = initialize_native_v2(Arc::clone(&chain_spec));
        let snapshot = DogeosL1FeeSnapshot::load_latest(&provider).unwrap();
        let execution_client = provider.clone();
        let simulation_client = provider.clone();
        let simulation_evm = ScrollEvmConfig::dogeos(Arc::clone(&chain_spec));
        let inner = EthTransactionValidatorBuilder::new(
            provider,
            ScrollEvmConfig::dogeos(Arc::clone(&chain_spec)),
        )
        .no_eip4844()
        .build(InMemoryBlobStore::default());
        // Same admission path as the production pool builder.
        let validator = DogeosTransactionValidator::new(inner, snapshot).with_admission_check(
            move |transaction| {
                validate_code_witness(
                    &simulation_client,
                    &simulation_evm,
                    transaction,
                    Default::default(),
                )
                .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)
            },
        );
        let validate =
            |transaction| validator.validate_one(TransactionOrigin::External, transaction);
        let pooled = |signed: ScrollTransactionSigned, sender| {
            let encoded_length = signed.encode_2718_len();
            DogeosPooledTransaction::new(Recovered::new_unchecked(signed, sender), encoded_length)
        };
        // EVM simulation of the next block, independent of the pool's own checks.
        let execute = |transaction| {
            validate_code_witness(
                &execution_client,
                &ScrollEvmConfig::dogeos(Arc::clone(&chain_spec)),
                &transaction,
                Default::default(),
            )
        };

        let authorization = SignedAuthorization::new_unchecked(
            Authorization {
                chain_id: U256::from(chain_id),
                address: delegate,
                nonce: 0,
            },
            0,
            U256::from(1),
            U256::from(1),
        );
        let set_code = |gas_limit, authorization_list, hash_byte| {
            pooled(
                Signed::new_unchecked(
                    TxEip7702 {
                        chain_id,
                        gas_limit,
                        max_fee_per_gas: 1,
                        to: sender,
                        authorization_list,
                        ..Default::default()
                    },
                    Signature::test_signature(),
                    B256::repeat_byte(hash_byte),
                )
                .into(),
                sender,
            )
        };
        // 21,000 base plus 25,000 per authorization.
        let outcome = validate(set_code(46_000, vec![authorization.clone()], 0x30));
        assert!(outcome.is_valid(), "{outcome:?}");
        assert!(matches!(
            validate(set_code(45_999, vec![authorization.clone()], 0x31)).as_invalid(),
            Some(InvalidPoolTransactionError::IntrinsicGasTooLow)
        ));
        // Execution charges the same per-authorization gas and also requires authorizations.
        assert!(execute(set_code(46_000, vec![authorization.clone()], 0x50)).is_ok());
        let error = execute(set_code(45_999, vec![authorization], 0x51)).unwrap_err();
        assert!(
            matches!(
                &error,
                dogeos_reth_txpool::CodeWitnessValidationError::Indeterminate(message)
                    if message.contains("call gas cost (46000)")
            ),
            "{error:?}"
        );
        let error = execute(set_code(46_000, vec![], 0x52)).unwrap_err();
        assert!(
            matches!(
                &error,
                dogeos_reth_txpool::CodeWitnessValidationError::Indeterminate(message)
                    if message.contains("empty authorization list")
            ),
            "{error:?}"
        );
        assert!(matches!(
            validate(set_code(46_000, vec![], 0x32)).as_invalid(),
            Some(InvalidPoolTransactionError::Eip7702(
                Eip7702PoolTransactionError::MissingEip7702AuthorizationList
            ))
        ));

        // EIP-3607 is relaxed only for delegation code.
        let outcome = validate(transaction(delegated_sender, chain_id, 0x33));
        assert!(outcome.is_valid(), "{outcome:?}");
        assert!(matches!(
            validate(transaction(contract_sender, chain_id, 0x34)).as_invalid(),
            Some(InvalidPoolTransactionError::Consensus(
                InvalidTransactionError::SignerAccountHasBytecode
            ))
        ));
        assert!(execute(transaction(delegated_sender, chain_id, 0x53)).is_ok());
        let error = execute(transaction(contract_sender, chain_id, 0x54)).unwrap_err();
        assert!(
            matches!(
                &error,
                dogeos_reth_txpool::CodeWitnessValidationError::Indeterminate(message)
                    if message.contains("senders with deployed code")
            ),
            "{error:?}"
        );

        // 100 nonzero bytes: 22,600 intrinsic gas, 25,000 EIP-7623 floor.
        let calldata = |gas_limit, hash_byte| {
            pooled(
                Signed::new_unchecked(
                    TxLegacy {
                        chain_id: Some(chain_id),
                        gas_price: 1,
                        gas_limit,
                        to: TxKind::Call(Address::ZERO),
                        input: Bytes::from(vec![0xff; 100]),
                        ..Default::default()
                    },
                    Signature::test_signature(),
                    B256::repeat_byte(hash_byte),
                )
                .into(),
                sender,
            )
        };
        for gas_limit in [22_600, 24_999] {
            assert!(matches!(
                validate(calldata(gas_limit, 0x35)).as_invalid(),
                Some(InvalidPoolTransactionError::IntrinsicGasTooLow)
            ));
        }
        let outcome = validate(calldata(25_000, 0x36));
        assert!(outcome.is_valid(), "{outcome:?}");

        // Execution draws the calldata-floor line at the same gas limit.
        let error = execute(calldata(24_999, 0x37)).unwrap_err();
        assert!(
            matches!(
                &error,
                dogeos_reth_txpool::CodeWitnessValidationError::Indeterminate(message)
                    if message.contains("floor")
            ),
            "{error:?}"
        );
        assert!(execute(calldata(25_000, 0x38)).is_ok());

        // EIP-7825 gas-limit cap: applied by execution from Tsuki, and by the pool through the
        // same EVM configuration. Before Tsuki neither side caps a transaction's gas limit.
        let cap = dogeos_evm2::gas::TSUKI_TX_GAS_LIMIT_CAP;
        let with_gas_limit = |gas_limit, hash_byte| {
            pooled(
                Signed::new_unchecked(
                    TxLegacy {
                        chain_id: Some(chain_id),
                        gas_price: 1,
                        gas_limit,
                        to: TxKind::Call(Address::ZERO),
                        ..Default::default()
                    },
                    Signature::test_signature(),
                    B256::repeat_byte(hash_byte),
                )
                .into(),
                sender,
            )
        };
        let outcome = validate(with_gas_limit(cap, 0x40));
        assert!(outcome.is_valid(), "{outcome:?}");
        assert!(execute(with_gas_limit(cap, 0x41)).is_ok());
        let outcome = validate(with_gas_limit(cap + 1, 0x42));
        let executed = execute(with_gas_limit(cap + 1, 0x43));
        if spec.enables(DogeOSSpecId::TSUKI) {
            assert!(
                matches!(
                    outcome.as_invalid(),
                    Some(InvalidPoolTransactionError::Consensus(
                        InvalidTransactionError::GasLimitTooHigh
                    ))
                ),
                "{outcome:?}"
            );
            let error = executed.unwrap_err();
            assert!(
                matches!(
                    &error,
                    dogeos_reth_txpool::CodeWitnessValidationError::Indeterminate(message)
                        if message.contains("greater than the cap")
                ),
                "{error:?}"
            );
        } else {
            assert!(outcome.is_valid(), "{outcome:?}");
            assert!(executed.is_ok(), "{executed:?}");
        }

        // EIP-3860 initcode limit, from the Shanghai baseline on both sides.
        let max_initcode = evm2::constants::MAX_INITCODE_SIZE;
        let create = |initcode_len, hash_byte| {
            pooled(
                Signed::new_unchecked(
                    TxLegacy {
                        chain_id: Some(chain_id),
                        gas_price: 1,
                        gas_limit: 2_000_000,
                        to: TxKind::Create,
                        input: Bytes::from(vec![0; initcode_len]),
                        ..Default::default()
                    },
                    Signature::test_signature(),
                    B256::repeat_byte(hash_byte),
                )
                .into(),
                sender,
            )
        };
        let outcome = validate(create(max_initcode, 0x44));
        assert!(outcome.is_valid(), "{outcome:?}");
        assert!(execute(create(max_initcode, 0x45)).is_ok());
        assert!(matches!(
            validate(create(max_initcode + 1, 0x46)).as_invalid(),
            Some(InvalidPoolTransactionError::ExceedsMaxInitCodeSize(_, _))
        ));
        let error = execute(create(max_initcode + 1, 0x47)).unwrap_err();
        assert!(
            matches!(
                &error,
                dogeos_reth_txpool::CodeWitnessValidationError::Indeterminate(message)
                    if message.contains("initcode size limit")
            ),
            "{error:?}"
        );
    }

    #[test]
    fn restart_hydrates_persisted_native_v2_head_before_next_callback() {
        use dogeos_evm2::l1block::{
            L1_BASE_FEE_SLOT, L1_COMMIT_SCALAR_SLOT, L1_GAS_PRICE_ORACLE_ADDRESS,
        };
        use evm2::evm::AccountInfo;
        use reth_trie_common::bundle_state::BundleState;

        let sender = Address::repeat_byte(0x31);
        let mut genesis = DOGEOS_CHIKYU.genesis().clone();
        genesis.alloc.insert(
            sender,
            GenesisAccount {
                balance: U256::MAX,
                ..Default::default()
            },
        );
        let chain_spec = Arc::new(
            DogeosChainSpecBuilder::dogeos_chikyu()
                .genesis(genesis)
                .build(DOGEOS_CHIKYU.config),
        );
        let factory = create_test_provider_factory_with_node_types::<DogeosNodeTypes>(Arc::clone(
            &chain_spec,
        ));
        init_genesis_with_settings(&factory, StorageSettings::v2()).unwrap();
        let first_provider = BlockchainProvider::new(factory.clone()).unwrap();
        let genesis_head = first_provider.latest_header().unwrap().unwrap();
        let genesis_snapshot = DogeosL1FeeSnapshot::load_latest(&first_provider).unwrap();
        let genesis_inner = EthTransactionValidatorBuilder::new(
            first_provider.clone(),
            ScrollEvmConfig::dogeos(Arc::clone(&chain_spec)),
        )
        .no_eip4844()
        .build(InMemoryBlobStore::default());
        let genesis_validator = DogeosTransactionValidator::new(genesis_inner, genesis_snapshot);
        assert!(
            genesis_validator
                .validate_one(
                    TransactionOrigin::External,
                    transaction(sender, chain_spec.chain().id(), 0x30),
                )
                .is_valid()
        );
        let state = first_provider.latest().unwrap();
        let oracle = state
            .basic_account(&L1_GAS_PRICE_ORACLE_ADDRESS)
            .unwrap()
            .unwrap();
        let slot_key = B256::from(L1_BASE_FEE_SLOT);
        let old_fee = state
            .storage(L1_GAS_PRICE_ORACLE_ADDRESS, slot_key)
            .unwrap()
            .unwrap_or_default();
        let old_commit_scalar = state
            .storage(
                L1_GAS_PRICE_ORACLE_ADDRESS,
                B256::from(L1_COMMIT_SCALAR_SLOT),
            )
            .unwrap()
            .unwrap_or_default();
        drop(state);

        let oracle_info = AccountInfo {
            balance: oracle.balance,
            nonce: oracle.nonce,
            code_hash: oracle.bytecode_hash.unwrap_or_default(),
            code: None,
            ..Default::default()
        };
        let new_fee = U256::MAX;
        let new_commit_scalar = U256::from(1_000_000_000_u64);
        let bundle = BundleState::builder(1..=1)
            .state_present_account_info(L1_GAS_PRICE_ORACLE_ADDRESS, oracle_info.clone())
            .state_storage(
                L1_GAS_PRICE_ORACLE_ADDRESS,
                HashMap::from_iter([
                    (L1_BASE_FEE_SLOT, (old_fee, new_fee)),
                    (
                        L1_COMMIT_SCALAR_SLOT,
                        (old_commit_scalar, new_commit_scalar),
                    ),
                ]),
            )
            .revert_account_info(1, L1_GAS_PRICE_ORACLE_ADDRESS, Some(Some(oracle_info)))
            .revert_storage(
                1,
                L1_GAS_PRICE_ORACLE_ADDRESS,
                vec![
                    (L1_BASE_FEE_SLOT, old_fee),
                    (L1_COMMIT_SCALAR_SLOT, old_commit_scalar),
                ],
            )
            .build();
        let outcome = ExecutionOutcome::new(bundle, vec![vec![]], 1, Vec::new());
        let hashed_state = outcome.hash_state_slow::<KeccakKeyHasher>().into_sorted();
        let block = RecoveredBlock::new_unhashed(
            Block {
                header: alloy_consensus::Header {
                    parent_hash: genesis_head.hash(),
                    number: 1,
                    timestamp: genesis_head.timestamp + 1,
                    gas_limit: 30_000_000,
                    ..Default::default()
                },
                body: Default::default(),
            },
            Vec::new(),
        );

        let writer = factory.provider_rw().unwrap();
        writer
            .append_blocks_with_state(vec![block], &outcome, hashed_state)
            .unwrap();
        writer.commit().unwrap();
        drop(first_provider);

        let restarted = BlockchainProvider::new(factory).unwrap();
        let snapshot = DogeosL1FeeSnapshot::load_latest(&restarted).unwrap();
        assert_eq!(snapshot.number(), 1);
        assert_eq!(snapshot.timestamp(), genesis_head.timestamp + 1);
        assert_ne!(snapshot.head_hash(), genesis_head.hash());
        let restarted_state = restarted.latest().unwrap();
        assert_eq!(
            restarted_state
                .storage(L1_GAS_PRICE_ORACLE_ADDRESS, slot_key)
                .unwrap(),
            Some(new_fee)
        );
        drop(restarted_state);

        let inner = EthTransactionValidatorBuilder::new(
            restarted,
            ScrollEvmConfig::dogeos(Arc::clone(&chain_spec)),
        )
        .no_eip4844()
        .build(InMemoryBlobStore::default());
        let validator = DogeosTransactionValidator::new(inner, snapshot);
        assert!(matches!(
            validator
                .validate_one(
                    TransactionOrigin::External,
                    transaction(sender, chain_spec.chain().id(), 0x31),
                )
                .as_invalid(),
            Some(InvalidPoolTransactionError::Consensus(
                InvalidTransactionError::GasUintOverflow
            ))
        ));
    }
}
