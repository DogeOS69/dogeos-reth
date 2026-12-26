//! Audit 10008: run upstream maintenance over the DogeOS adapter and a real state provider.
use super::*;
use alloy_consensus::BlockHeader;
use dogeos_reth_evm::{MAX_L2_BASE_FEE, ScrollBaseFeeProvider};
use evm2::evm::AccountInfo;
use futures::channel::mpsc;
use reth_chain_state::{CanonicalInMemoryStateWriter, ExecutedBlock, NewCanonicalChain};
use reth_evm::database::StateProviderDatabase;
use reth_primitives_traits::SealedBlock;
use reth_provider::test_utils::create_test_provider_factory_with_node_types_and_in_memory_state_writer;
use reth_storage_api::HeaderProvider;
use reth_tasks::Runtime;
use reth_transaction_pool::{
    BlockInfo, CanonicalStateUpdate, Pool, PoolTransaction, PoolUpdateKind, TransactionPoolExt,
};
use reth_trie_common::bundle_state::BundleState;

const SLOT: U256 = U256::from_limbs([101, 0, 0, 0]);
const GAS_LIMIT: u64 = 20_000_000;
// The dev chain activates Tsuki at genesis: elasticity 10, change denominator 48.
const GAS_TARGET: u64 = GAS_LIMIT / 10;
const SENDER: Address = Address::repeat_byte(0x71);

type TestPool = Pool<
    TransactionValidationTaskExecutor<
        DogeosTransactionValidator<NativeProvider, DogeosPooledTransaction, ScrollEvmConfig>,
    >,
    CoinbaseTipOrdering<DogeosPooledTransaction>,
    InMemoryBlobStore,
>;

fn fixture() -> (
    NativeProvider,
    CanonicalInMemoryStateWriter<DogeosPrimitives>,
    TestPool,
    tokio::task::JoinHandle<()>,
) {
    fixture_with(DogeosChainSpecBuilder::dev())
}

fn fixture_with(
    builder: DogeosChainSpecBuilder,
) -> (
    NativeProvider,
    CanonicalInMemoryStateWriter<DogeosPrimitives>,
    TestPool,
    tokio::task::JoinHandle<()>,
) {
    let mut genesis = DOGEOS_DEV.genesis().clone();
    genesis.alloc.insert(
        SENDER,
        GenesisAccount {
            balance: U256::MAX,
            ..Default::default()
        },
    );
    let chain_spec = Arc::new(builder.genesis(genesis).build(DOGEOS_DEV.config));
    let (provider, writer) = provider_with_writer(chain_spec.clone());
    let validator =
        EthTransactionValidatorBuilder::new(provider.clone(), ScrollEvmConfig::dogeos(chain_spec))
            .no_eip4844()
            .build(InMemoryBlobStore::default());
    // L1 fee validation has its own tests; this fixture isolates the L2 pending base fee.
    let (validator, task) =
        TransactionValidationTaskExecutor::new(DogeosTransactionValidator::disabled(validator));
    let task = tokio::spawn(task.run());
    let pool = Pool::new(
        validator,
        CoinbaseTipOrdering::default(),
        InMemoryBlobStore::default(),
        Default::default(),
    );
    (provider, writer, pool, task)
}

fn provider_with_writer(
    chain_spec: Arc<DogeosChainSpec>,
) -> (
    NativeProvider,
    CanonicalInMemoryStateWriter<DogeosPrimitives>,
) {
    let (factory, writer) = create_test_provider_factory_with_node_types_and_in_memory_state_writer::<
        DogeosNodeTypes,
    >(chain_spec);
    init_genesis_with_settings(&factory, StorageSettings::v2()).unwrap();
    let writer = CanonicalInMemoryStateWriter::new(factory.chain_info_headers().unwrap(), writer);
    let provider = BlockchainProvider::with_canonical_in_memory_state(
        factory,
        writer.canonical_in_memory_state().clone(),
    );
    (provider, writer)
}

fn block(
    provider: &NativeProvider,
    parent: B256,
    number: u64,
    base_fee: u64,
    gas_used: u64,
    overhead: u64,
) -> ExecutedBlock<DogeosPrimitives> {
    let chain_spec = provider.chain_spec();
    let address = chain_spec.config.l1_config.l2_system_config_address;
    let header = alloy_consensus::Header {
        parent_hash: parent,
        number,
        timestamp: chain_spec.genesis().timestamp + number,
        gas_limit: GAS_LIMIT,
        gas_used,
        base_fee_per_gas: Some(base_fee),
        // Distinguish same-height siblings even when their fee/header fields otherwise match.
        extra_data: Bytes::from(overhead.to_be_bytes().to_vec()),
        ..Default::default()
    };
    let recovered = RecoveredBlock::new_unhashed(
        Block {
            header,
            body: Default::default(),
        },
        vec![],
    );
    let mut executed = ExecutedBlock {
        recovered_block: Arc::new(recovered),
        ..Default::default()
    };
    Arc::make_mut(&mut executed.execution_output).state = BundleState::new(
        [(
            address,
            Some(AccountInfo::default()),
            Some(AccountInfo::default()),
            [(SLOT, (U256::ZERO, U256::from(overhead)))]
                .into_iter()
                .collect(),
        )],
        [[(
            address,
            Some(Some(AccountInfo::default())),
            Vec::<(U256, U256)>::new(),
        )]],
        [],
    );
    executed
}

fn commit(
    writer: &mut CanonicalInMemoryStateWriter<DogeosPrimitives>,
    blocks: Vec<ExecutedBlock<DogeosPrimitives>>,
) {
    writer.update_chain(NewCanonicalChain::Commit { new: blocks });
}

fn chain(block: &ExecutedBlock<DogeosPrimitives>) -> Arc<Chain<DogeosPrimitives>> {
    Arc::new(Chain::new(
        [block.recovered_block.as_ref().clone()],
        ExecutionOutcome {
            bundle: block.execution_output.state.clone(),
            first_block: block.recovered_block.number(),
            receipts: vec![vec![]],
            ..Default::default()
        },
        BTreeMap::new(),
    ))
}

fn builder_fee(provider: &NativeProvider, hash: B256) -> u64 {
    let header = provider.header(hash).unwrap().unwrap();
    let mut db = StateProviderDatabase::new(reth_storage_api::EvmStateProviderAdapter(
        provider.state_by_block_hash(hash).unwrap(),
    ));
    ScrollBaseFeeProvider::new(provider.chain_spec())
        .predict_next_block_base_fee(&mut db, &header)
        .unwrap()
}

async fn wait_for_head(pool: &TestPool, hash: B256) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while pool.block_info().last_seen_block_hash != hash {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

fn start(
    provider: &NativeProvider,
    pool: &TestPool,
    max_update_depth: u64,
) -> (
    mpsc::UnboundedSender<CanonStateNotification<DogeosPrimitives>>,
    tokio::task::JoinHandle<()>,
) {
    let (tx, rx) = mpsc::unbounded();
    // Spawn through the helper that `DogeosPoolBuilder::build_pool` calls, so these tests fail if
    // the helper stops installing the DogeOS maintenance wrapper. They do not cover the builder's
    // call site: a builder that bypassed the helper would still pass.
    let task = tokio::spawn(dogeos_pool_maintenance_future(
        provider.clone(),
        pool.clone(),
        rx,
        Runtime::test(),
        MaintainPoolConfig {
            max_update_depth,
            ..Default::default()
        },
    ));
    (tx, task)
}

fn priced_transaction(provider: &NativeProvider, price: u64) -> DogeosPooledTransaction {
    let signed: ScrollTransactionSigned = Signed::new_unchecked(
        TxLegacy {
            chain_id: Some(provider.chain_spec().chain().id()),
            gas_price: price as u128,
            gas_limit: 21_000,
            to: TxKind::Call(Address::ZERO),
            ..Default::default()
        },
        Signature::test_signature(),
        B256::repeat_byte(0x72),
    )
    .into();
    let len = signed.encode_2718_len();
    DogeosPooledTransaction::new(Recovered::new_unchecked(signed, SENDER), len)
}

#[tokio::test]
async fn cap_priced_transaction_is_pending_and_announced_on_startup() {
    let (provider, mut writer, pool, validator) = fixture();
    let parent = block(
        &provider,
        provider.chain_spec().genesis_hash(),
        1,
        MAX_L2_BASE_FEE,
        GAS_LIMIT,
        0,
    );
    let hash = parent.recovered_block.hash();
    commit(&mut writer, vec![parent.clone()]);
    let header = parent.recovered_block.header();
    let stateless = provider
        .chain_spec()
        .next_block_base_fee(header, header.timestamp())
        .unwrap();
    assert!(stateless > MAX_L2_BASE_FEE);

    // Reproduce the original bug with the exact fee emitted by upstream maintenance.
    pool.set_block_info(BlockInfo {
        last_seen_block_hash: hash,
        block_gas_limit: GAS_LIMIT,
        pending_basefee: stateless,
        ..Default::default()
    });
    let tx = priced_transaction(&provider, MAX_L2_BASE_FEE);
    let tx_hash = *tx.hash();
    let mut gossip = pool.pending_transactions_listener();
    pool.add_transaction(TransactionOrigin::External, tx)
        .await
        .unwrap();
    assert_eq!(pool.pool_size().pending, 0);
    assert_eq!(pool.pool_size().basefee, 1);
    assert!(gossip.try_recv().is_err());

    // Force the wait to observe maintenance's startup update, rather than the setup above.
    pool.set_block_info(BlockInfo {
        block_gas_limit: GAS_LIMIT,
        pending_basefee: stateless,
        ..Default::default()
    });
    let (_events, maintenance) = start(&provider, &pool, 64);
    wait_for_head(&pool, hash).await;
    assert_eq!(
        pool.block_info().pending_basefee,
        builder_fee(&provider, hash)
    );
    assert_eq!(pool.block_info().pending_basefee, MAX_L2_BASE_FEE);
    assert_eq!(pool.pool_size().pending, 1);
    assert_eq!(pool.pool_size().basefee, 0);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), gossip.recv())
            .await
            .unwrap(),
        Some(tx_hash)
    );
    maintenance.abort();
    validator.abort();
}

#[tokio::test]
async fn commit_uses_event_state_even_when_provider_is_ahead_and_reorg_changes_overhead() {
    let (provider, mut writer, pool, validator) = fixture();
    let genesis = provider.chain_spec().genesis_hash();
    let (events, maintenance) = start(&provider, &pool, 64);
    wait_for_head(&pool, genesis).await;

    let first = block(&provider, genesis, 1, 1_000_000_000, GAS_LIMIT, 100_000_000);
    let first_hash = first.recovered_block.hash();
    let second = block(
        &provider,
        first_hash,
        2,
        1_000_000_000,
        GAS_LIMIT,
        800_000_000,
    );
    let second_hash = second.recovered_block.hash();
    commit(&mut writer, vec![first.clone(), second.clone()]);
    assert_ne!(
        builder_fee(&provider, first_hash),
        builder_fee(&provider, second_hash)
    );
    events
        .unbounded_send(CanonStateNotification::Commit { new: chain(&first) })
        .unwrap();
    wait_for_head(&pool, first_hash).await;
    assert_eq!(pool.block_info().pending_basefee, 1_168_750_000);
    assert_eq!(
        pool.block_info().pending_basefee,
        builder_fee(&provider, first_hash)
    );
    events
        .unbounded_send(CanonStateNotification::Commit {
            new: chain(&second),
        })
        .unwrap();
    wait_for_head(&pool, second_hash).await;
    assert_eq!(pool.block_info().pending_basefee, 1_037_500_000);
    assert_eq!(
        pool.block_info().pending_basefee,
        builder_fee(&provider, second_hash)
    );

    let sibling = block(
        &provider,
        first_hash,
        2,
        1_000_000_000,
        GAS_LIMIT,
        400_000_000,
    );
    let sibling_hash = sibling.recovered_block.hash();
    writer.update_chain(NewCanonicalChain::Reorg {
        new: vec![sibling.clone()],
        old: vec![second.clone()],
    });
    events
        .unbounded_send(CanonStateNotification::Reorg {
            old: chain(&second),
            new: chain(&sibling),
        })
        .unwrap();
    wait_for_head(&pool, sibling_hash).await;
    assert_eq!(pool.block_info().pending_basefee, 1_112_500_000);
    assert_eq!(
        pool.block_info().pending_basefee,
        builder_fee(&provider, sibling_hash)
    );
    maintenance.abort();
    validator.abort();
}

#[tokio::test]
async fn deep_commit_replaces_stateless_fee_and_preserves_head_fields() {
    let (provider, mut writer, pool, validator) = fixture();
    let genesis = provider.chain_spec().genesis_hash();
    let (events, maintenance) = start(&provider, &pool, 1);
    wait_for_head(&pool, genesis).await;
    let first = block(&provider, genesis, 1, MAX_L2_BASE_FEE, GAS_LIMIT, 0);
    let second = block(
        &provider,
        first.recovered_block.hash(),
        2,
        MAX_L2_BASE_FEE,
        GAS_LIMIT,
        0,
    );
    let hash = second.recovered_block.hash();
    commit(&mut writer, vec![first, second.clone()]);
    events
        .unbounded_send(CanonStateNotification::Commit {
            new: chain(&second),
        })
        .unwrap();
    wait_for_head(&pool, hash).await;
    let info = pool.block_info();
    assert_eq!(info.pending_basefee, builder_fee(&provider, hash));
    assert_eq!(info.last_seen_block_number, 2);
    assert_eq!(info.block_gas_limit, GAS_LIMIT);
    maintenance.abort();
    validator.abort();
}

#[tokio::test]
async fn default_and_non_default_overhead_match_builder_at_target_and_full_gas() {
    let (provider, mut writer, pool, validator) = fixture();
    let adapter = DogeosPoolMaintenance::new(pool.clone(), provider.clone());
    let mut parent = provider.chain_spec().genesis_hash();
    let mut number = 0;
    for overhead in [0, 400_000_000, 420_000_000_000] {
        for gas_used in [GAS_TARGET, GAS_LIMIT] {
            number += 1;
            let head = block(&provider, parent, number, 1_000_000_000, gas_used, overhead);
            parent = head.recovered_block.hash();
            commit(&mut writer, vec![head]);
            adapter.set_block_info(BlockInfo {
                last_seen_block_hash: parent,
                pending_basefee: u64::MAX,
                ..Default::default()
            });
            assert_eq!(
                pool.block_info().pending_basefee,
                builder_fee(&provider, parent)
            );
        }
    }
    validator.abort();
}

#[tokio::test]
async fn pending_fee_applies_tsuki_v2_when_the_next_block_activates_it() {
    // Block 1 is one second before TsukiV2, so its child is the first TsukiV2 block.
    let activation = DOGEOS_DEV.genesis().timestamp + 2;
    let (provider, mut writer, pool, validator) =
        fixture_with(DogeosChainSpecBuilder::dev().with_fork(
            DogeosHardfork::TsukiV2,
            ForkCondition::Timestamp(activation),
        ));
    let adapter = DogeosPoolMaintenance::new(pool.clone(), provider.clone());
    let head = block(
        &provider,
        provider.chain_spec().genesis_hash(),
        1,
        9_500_000_000,
        GAS_LIMIT,
        100_000_000,
    );
    let hash = head.recovered_block.hash();
    assert_eq!(head.recovered_block.timestamp(), activation - 1);
    commit(&mut writer, vec![head]);
    adapter.set_block_info(BlockInfo {
        last_seen_block_hash: hash,
        pending_basefee: u64::MAX,
        ..Default::default()
    });
    // D48/E10 under the 420,000 gwei cap, not D8/E2 clamped at 10 gwei.
    assert_eq!(pool.block_info().pending_basefee, 11_262_500_000);
    assert_eq!(builder_fee(&provider, hash), 11_262_500_000);
    validator.abort();
}

#[tokio::test]
async fn unavailable_head_keeps_previous_fee_then_recovers() {
    let (provider, mut writer, pool, validator) = fixture();
    let adapter = DogeosPoolMaintenance::new(pool.clone(), provider.clone());
    let unknown = BlockInfo {
        last_seen_block_hash: B256::repeat_byte(0xff),
        last_seen_block_number: 2,
        block_gas_limit: GAS_LIMIT,
        pending_basefee: 0,
        pending_blob_fee: Some(7),
    };

    // Before any head has been applied there is no previous fee: fail closed at the cap.
    adapter.set_block_info(unknown);
    let actual = pool.block_info();
    assert_eq!(actual.pending_basefee, MAX_L2_BASE_FEE);
    assert_eq!(actual.last_seen_block_hash, unknown.last_seen_block_hash);
    assert_eq!(actual.pending_blob_fee, Some(7));

    // Readable head: 1 gwei full parent with 400M overhead, (1e9 - 4e8) * (1 + 9/48) + 4e8.
    let head = block(
        &provider,
        provider.chain_spec().genesis_hash(),
        1,
        1_000_000_000,
        GAS_LIMIT,
        400_000_000,
    );
    let hash = head.recovered_block.hash();
    commit(&mut writer, vec![head]);
    adapter.set_block_info(BlockInfo {
        last_seen_block_hash: hash,
        pending_basefee: 0,
        ..unknown
    });
    assert_eq!(pool.block_info().pending_basefee, 1_112_500_000);

    // A priced-out transaction stays parked while the next head is unreadable.
    let underpriced = priced_transaction(&provider, 1_000_000_000);
    pool.add_transaction(TransactionOrigin::External, underpriced)
        .await
        .unwrap();
    assert_eq!(pool.pool_size().basefee, 1);
    adapter.on_canonical_state_change(CanonicalStateUpdate {
        new_tip: &SealedBlock::seal_slow(Block {
            header: alloy_consensus::Header {
                number: 2,
                gas_limit: GAS_LIMIT,
                ..Default::default()
            },
            body: Default::default(),
        }),
        pending_block_base_fee: 0,
        pending_block_blob_fee: None,
        changed_accounts: vec![],
        mined_transactions: vec![],
        update_kind: PoolUpdateKind::Commit,
    });
    assert_eq!(pool.block_info().pending_basefee, 1_112_500_000);
    assert_eq!(pool.pool_size().pending, 0);
    assert_eq!(pool.pool_size().basefee, 1);

    // Recovery: a readable head restores the exact fee.
    adapter.set_block_info(BlockInfo {
        last_seen_block_hash: provider.chain_spec().genesis_hash(),
        ..unknown
    });
    assert_eq!(
        pool.block_info().pending_basefee,
        builder_fee(&provider, provider.chain_spec().genesis_hash())
    );
    validator.abort();
}

#[tokio::test]
async fn reorg_reinserts_mined_transaction_with_the_new_head_fee() {
    use reth_trie_common::bundle_state::{AccountStatus, BundleAccount};

    let (provider, mut writer, pool, validator) = fixture();
    let genesis = provider.chain_spec().genesis_hash();
    let (events, maintenance) = start(&provider, &pool, 64);
    wait_for_head(&pool, genesis).await;
    let tx = priced_transaction(&provider, MAX_L2_BASE_FEE);
    let hash = *tx.hash();
    pool.add_transaction(TransactionOrigin::External, tx.clone())
        .await
        .unwrap();
    assert_eq!(pool.pool_size().pending, 1);

    let mut old = block(&provider, genesis, 1, MAX_L2_BASE_FEE, GAS_LIMIT, 0);
    old.recovered_block = Arc::new(RecoveredBlock::new_unhashed(
        Block {
            header: old.recovered_block.header().clone(),
            body: alloy_consensus::BlockBody {
                transactions: vec![tx.into_consensus().into_inner()],
                ..Default::default()
            },
        },
        vec![SENDER],
    ));
    let original = AccountInfo {
        balance: U256::MAX,
        ..Default::default()
    };
    let present = AccountInfo {
        nonce: 1,
        balance: U256::MAX - U256::from(21_000_u64 * MAX_L2_BASE_FEE),
        ..Default::default()
    };
    Arc::make_mut(&mut old.execution_output).state.state.insert(
        SENDER,
        BundleAccount::new(
            Some(original),
            Some(present),
            Default::default(),
            AccountStatus::Changed,
        ),
    );
    commit(&mut writer, vec![old.clone()]);
    events
        .unbounded_send(CanonStateNotification::Commit { new: chain(&old) })
        .unwrap();
    wait_for_head(&pool, old.recovered_block.hash()).await;
    assert!(!pool.contains(&hash));

    let new = block(
        &provider,
        genesis,
        1,
        MAX_L2_BASE_FEE,
        GAS_LIMIT,
        400_000_000,
    );
    writer.update_chain(NewCanonicalChain::Reorg {
        old: vec![old.clone()],
        new: vec![new.clone()],
    });
    let mut gossip = pool.pending_transactions_listener();
    events
        .unbounded_send(CanonStateNotification::Reorg {
            old: chain(&old),
            new: chain(&new),
        })
        .unwrap();
    wait_for_head(&pool, new.recovered_block.hash()).await;
    assert_eq!(
        pool.block_info().pending_basefee,
        builder_fee(&provider, new.recovered_block.hash())
    );
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), gossip.recv())
            .await
            .unwrap(),
        Some(hash)
    );
    assert_eq!(pool.pool_size().pending, 1);
    maintenance.abort();
    validator.abort();
}

#[tokio::test]
async fn frame_priority_and_eligibility_follow_the_approved_heads_da_fee() {
    use dogeos_evm2::l1block::{L1_BASE_FEE_SLOT, L1_GAS_PRICE_ORACLE_ADDRESS};
    use reth_transaction_pool::{
        BestTransactionsAttributes, Priority, TransactionListenerKind, TransactionOrdering,
    };

    let (spec, _, mut frame) = frame_fixture(true);
    let base = spec.genesis_header().base_fee_per_gas().unwrap();
    let (provider, mut writer) = provider_with_writer(spec.clone());
    let inner = || {
        EthTransactionValidatorBuilder::new(provider.clone(), ScrollEvmConfig::dogeos(spec.clone()))
            .no_eip4844()
            .build(InMemoryBlobStore::default())
            .with_frame_validation()
    };
    let validator = DogeosTransactionValidator::new(
        inner(),
        DogeosL1FeeSnapshot::load_latest(&provider).unwrap(),
    );
    let ordering = CoinbaseTipOrdering::default();
    let pool = Pool::new(
        DogeosValidationExecutor::new(validator, 8, 0),
        ordering.clone(),
        InMemoryBlobStore::default(),
        Default::default(),
    );
    let info = BlockInfo {
        last_seen_block_hash: spec.genesis_hash(),
        block_gas_limit: GAS_LIMIT,
        pending_basefee: base,
        ..Default::default()
    };
    pool.set_block_info(info);

    // The budget buys exactly three wei of tip per gas before DA. The small
    // positive DA charge consumes part of the last wei per gas, leaving two.
    frame.fees.max_priority_fee_per_gas = U256::from(10);
    frame.fees.max_fee = U256::from(base + 3) * U256::from(frame.gas_limit());
    sign_frame(&mut frame);
    let rpc_id = frame.signature_hash();
    let encoded = frame.encoded_2718();
    let hash = keccak256(&encoded);
    let tx: DogeosPooledTransaction = PoolTransaction::recover_raw_transaction(&encoded).unwrap();
    assert_eq!(*tx.hash(), hash);
    assert_eq!(*tx.rpc_hash(), rpc_id);
    // Development nodes have no fee cache, but approved frames pay the same DA.
    let dev = DogeosTransactionValidator::disabled(inner())
        .validate_one(TransactionOrigin::External, tx.clone());
    assert_eq!(
        ordering.priority(dev.as_valid_transaction().unwrap().transaction(), base),
        Priority::Value(U256::from(2))
    );
    let mut gossip = pool.pending_transactions_listener();
    let mut rpc = pool.pending_transactions_listener_for(TransactionListenerKind::Rpc);
    pool.add_transaction(TransactionOrigin::External, tx)
        .await
        .unwrap();
    assert_eq!(gossip.try_recv().unwrap(), hash);
    assert_eq!(rpc.try_recv().unwrap(), rpc_id);
    assert_eq!(*pool.get(&rpc_id).unwrap().hash(), hash);
    assert!(pool.get_pooled_transaction_element(rpc_id).is_none());
    let wire = pool.get_pooled_transaction_element(hash).unwrap();
    assert_eq!(wire.encoded_2718(), encoded);
    assert_eq!(wire.inner().hash(), &hash);
    let accepted = pool.get(&hash).unwrap();
    assert_eq!(
        ordering.priority(&accepted.transaction, base),
        Priority::Value(U256::from(2))
    );
    let eligible = |fee| {
        pool.best_transactions_with_attributes(BestTransactionsAttributes::base_fee(fee))
            .next()
            .map(|tx| *tx.hash())
    };
    assert_eq!(eligible(base + 2), Some(hash));
    assert_eq!(eligible(base + 3), None);

    // Advance the canonical oracle without refreshing the separate fee cache.
    // Revalidation must read the new head and restore the full tip.
    let mut next = block(&provider, spec.genesis_hash(), 1, base, GAS_TARGET, 0);
    Arc::make_mut(&mut next.execution_output).state = BundleState::new(
        [(
            L1_GAS_PRICE_ORACLE_ADDRESS,
            Some(AccountInfo::default()),
            Some(AccountInfo::default()),
            [(L1_BASE_FEE_SLOT, (U256::ONE, U256::ZERO))]
                .into_iter()
                .collect(),
        )],
        [[(
            L1_GAS_PRICE_ORACLE_ADDRESS,
            Some(Some(AccountInfo::default())),
            [(L1_BASE_FEE_SLOT, U256::ONE)],
        )]],
        [],
    );
    let head = next.recovered_block.hash();
    commit(&mut writer, vec![next]);
    pool.set_block_info(BlockInfo {
        last_seen_block_hash: head,
        last_seen_block_number: 1,
        ..info
    });
    assert!(!pool.contains(&hash));
    assert!(pool.get(&rpc_id).is_none());
    DogeosPoolMaintenance::new(pool.clone(), provider)
        .revalidate_frame_transactions()
        .await;
    let repriced = pool.get(&hash).unwrap();
    assert_eq!(*pool.get(&rpc_id).unwrap().hash(), hash);
    assert_eq!(
        repriced.transaction.frame_validation().unwrap().head_hash,
        head
    );
    assert_eq!(
        ordering.priority(&repriced.transaction, base),
        Priority::Value(U256::from(3))
    );
    assert_eq!(eligible(base + 3), Some(hash));
}
