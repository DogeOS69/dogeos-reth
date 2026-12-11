use crate::{
    ScrollBlockAssembler, ScrollBlockExecutionCtx, ScrollBlockExecutorFactory, ScrollEvmEnv,
    ScrollReceiptBuilder, ScrollRethReceiptBuilder, spec_id_at_timestamp_and_number,
};
use alloc::sync::Arc;
use alloy_consensus::{Block, BlockBody, BlockHeader, Header};
#[cfg(feature = "std")]
use alloy_eips::Decodable2718;
#[cfg(feature = "std")]
use alloy_primitives::Bytes;
use alloy_primitives::{Address, B256, BlockNumber, BlockTimestamp, U256};
#[cfg(feature = "std")]
use alloy_rpc_types_engine::ExecutionData;
use core::convert::Infallible;
use dogeos_chainspec::{ChainConfig, DogeosChainSpec, ScrollChainConfig};
use dogeos_evm2::{
    DogeOSBlockEnv as BlockEnv, DogeOSBlockExt, DogeOSSpecId as ScrollSpecId, DogeOSTransaction,
};
use dogeos_hardforks::{DogeosHardfork, DogeosHardforks};
use dogeos_reth_primitives::{DogeosPrimitives, ScrollReceipt};
use reth_chainspec::EthChainSpec;
#[cfg(feature = "std")]
use reth_evm::{ConfigureEngineEvm, EvmEnvFor, ExecutableTxIterator};
use reth_evm::{
    ConfigureEvm,
    execute::{BlockExecutionError, BlockValidationError},
};
use reth_evm::{FromRecoveredTx, FromTxWithEncoded};
#[cfg(feature = "std")]
use reth_primitives_traits::TxTy;
use reth_primitives_traits::{NodePrimitives, SealedBlock, SealedHeader, SignedTransaction};
#[cfg(feature = "std")]
use reth_storage_errors::any::AnyError;

/// Complete Reth EVM configuration for Feynman+ DogeOS chains.
#[derive(Debug)]
pub struct ScrollEvmConfig<
    ChainSpec = DogeosChainSpec,
    N: NodePrimitives = DogeosPrimitives,
    R = ScrollRethReceiptBuilder,
> {
    executor_factory: ScrollBlockExecutorFactory<R, Arc<ChainSpec>>,
    block_assembler: ScrollBlockAssembler<ChainSpec>,
    _primitives: core::marker::PhantomData<N>,
}

#[cfg(feature = "std")]
impl<ChainSpec, N, R> ConfigureEngineEvm<ExecutionData> for ScrollEvmConfig<ChainSpec, N, R>
where
    ChainSpec: EthChainSpec<Header = Header>
        + ChainConfig<Config = ScrollChainConfig>
        + DogeosHardforks
        + 'static,
    N: NodePrimitives<
            Receipt = R::Receipt,
            SignedTx = R::Transaction,
            BlockHeader = Header,
            BlockBody = BlockBody<R::Transaction>,
            Block = Block<R::Transaction>,
        >,
    DogeOSTransaction: FromRecoveredTx<N::SignedTx> + FromTxWithEncoded<N::SignedTx>,
    R: ScrollReceiptBuilder<Receipt = ScrollReceipt, Transaction: SignedTransaction>,
    Self: Send + Sync + Unpin + Clone + 'static,
{
    fn evm_env_for_payload(&self, payload: &ExecutionData) -> Result<EvmEnvFor<Self>, Self::Error> {
        let timestamp = payload.payload.timestamp();
        let block_number = payload.payload.block_number();
        let spec_id = self.spec_id_at_timestamp_and_number(timestamp, block_number);
        let beneficiary = self
            .chain_spec()
            .chain_config()
            .fee_vault_address
            .unwrap_or_else(|| payload.payload.fee_recipient());

        Ok(ScrollEvmEnv::new(
            spec_id,
            BlockEnv {
                number: U256::from(block_number),
                beneficiary,
                timestamp: U256::from(timestamp),
                difficulty: U256::ONE,
                prevrandao: U256::ZERO,
                gas_limit: U256::from(payload.payload.gas_limit()),
                basefee: U256::from(payload.payload.saturated_base_fee_per_gas()),
                ..Default::default()
            },
            self.chain_spec().chain().id(),
        ))
    }

    fn context_for_payload(
        &self,
        payload: &ExecutionData,
    ) -> Result<ScrollBlockExecutionCtx, Self::Error> {
        Ok(ScrollBlockExecutionCtx {
            parent_hash: payload.parent_hash(),
        })
    }

    fn tx_iterator_for_payload(
        &self,
        payload: &ExecutionData,
    ) -> Result<impl ExecutableTxIterator<Self>, Self::Error> {
        let transactions = payload.payload.transactions().clone();
        let convert = |encoded: Bytes| {
            let transaction = TxTy::<Self::Primitives>::decode_2718_exact(encoded.as_ref())
                .map_err(AnyError::new)?;
            let signer = transaction.try_recover().map_err(AnyError::new)?;
            Ok::<_, AnyError>(transaction.with_signer(signer))
        };

        Ok((transactions, convert))
    }
}

impl<ChainSpec, N: NodePrimitives, R: Clone> Clone for ScrollEvmConfig<ChainSpec, N, R> {
    fn clone(&self) -> Self {
        Self {
            executor_factory: self.executor_factory.clone(),
            block_assembler: self.block_assembler.clone(),
            _primitives: self._primitives,
        }
    }
}

impl<ChainSpec> ScrollEvmConfig<ChainSpec>
where
    ChainSpec: DogeosHardforks + ChainConfig<Config = ScrollChainConfig>,
{
    pub fn dogeos(chain_spec: Arc<ChainSpec>) -> Self {
        Self::new(chain_spec, ScrollRethReceiptBuilder)
    }
}

impl<ChainSpec, N: NodePrimitives, R> ScrollEvmConfig<ChainSpec, N, R>
where
    ChainSpec: DogeosHardforks + ChainConfig<Config = ScrollChainConfig>,
{
    pub fn new(chain_spec: Arc<ChainSpec>, receipt_builder: R) -> Self {
        Self {
            block_assembler: ScrollBlockAssembler::new(Arc::clone(&chain_spec)),
            executor_factory: ScrollBlockExecutorFactory::new(
                receipt_builder,
                chain_spec,
                Default::default(),
            ),
            _primitives: core::marker::PhantomData,
        }
    }

    pub const fn chain_spec(&self) -> &Arc<ChainSpec> {
        self.executor_factory.spec()
    }

    pub fn spec_id_at_timestamp_and_number(
        &self,
        timestamp: BlockTimestamp,
        number: BlockNumber,
    ) -> ScrollSpecId {
        spec_id_at_timestamp_and_number(timestamp, number, self.chain_spec())
    }
}

/// Inputs that cannot be derived from the parent header while building the next block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScrollNextBlockEnvAttributes {
    pub timestamp: u64,
    pub suggested_fee_recipient: Address,
    pub gas_limit: u64,
    pub base_fee: u64,
}

impl<ChainSpec, N, R> ConfigureEvm for ScrollEvmConfig<ChainSpec, N, R>
where
    ChainSpec: EthChainSpec<Header = Header>
        + ChainConfig<Config = ScrollChainConfig>
        + DogeosHardforks
        + 'static,
    N: NodePrimitives<
            Receipt = R::Receipt,
            SignedTx = R::Transaction,
            BlockHeader = Header,
            BlockBody = BlockBody<R::Transaction>,
            Block = Block<R::Transaction>,
        >,
    DogeOSTransaction: FromRecoveredTx<N::SignedTx> + FromTxWithEncoded<N::SignedTx>,
    R: ScrollReceiptBuilder<Receipt = ScrollReceipt, Transaction: SignedTransaction>,
    Self: Send + Sync + Unpin + Clone + 'static,
{
    type Primitives = N;
    type Error = Infallible;
    type NextBlockEnvCtx = ScrollNextBlockEnvAttributes;
    type BlockExecutorFactory = ScrollBlockExecutorFactory<R, Arc<ChainSpec>>;
    type BlockAssembler = ScrollBlockAssembler<ChainSpec>;

    fn block_executor_factory(&self) -> &Self::BlockExecutorFactory {
        &self.executor_factory
    }

    fn block_assembler(&self) -> &Self::BlockAssembler {
        &self.block_assembler
    }

    fn validate_block_pre_execution<DB: reth_evm::Database>(
        &self,
        db: &mut DB,
        env: &ScrollEvmEnv,
        parent_hash: B256,
        parent: &SealedHeader<Header>,
    ) -> Result<(), BlockExecutionError> {
        let timestamp = env.block_env.timestamp.to();
        if !self
            .chain_spec()
            .dogeos_fork_activation(DogeosHardfork::Feynman)
            .active_at_timestamp_or_number(timestamp, env.block_env.number.to())
        {
            return Ok(());
        }
        let parent_inputs = crate::ScrollBaseFeeParent::from_header(parent.header())
            .filter(|_| parent.hash() == parent_hash)
            .ok_or_else(|| {
                BlockExecutionError::msg("cannot check the base fee: invalid parent header")
            })?;
        let expected = crate::ScrollBaseFeeProvider::new(self.chain_spec().clone())
            .next_block_base_fee_for_parent(db, &parent_inputs, timestamp)
            .map_err(BlockExecutionError::other)?;
        let got = env.block_env.basefee.saturating_to::<u64>();
        if got != expected {
            return Err(BlockValidationError::msg(format!(
                "invalid base fee: got {got}, expected {expected}"
            ))
            .into());
        }
        Ok(())
    }

    fn evm_env(&self, header: &Header) -> Result<ScrollEvmEnv, Self::Error> {
        let spec_id = self.spec_id_at_timestamp_and_number(header.timestamp(), header.number());
        let beneficiary = self
            .chain_spec()
            .chain_config()
            .fee_vault_address
            .unwrap_or_else(|| header.beneficiary());
        Ok(ScrollEvmEnv::new(
            spec_id,
            BlockEnv {
                number: U256::from(header.number()),
                beneficiary,
                timestamp: U256::from(header.timestamp()),
                gas_limit: U256::from(header.gas_limit()),
                basefee: U256::from(header.base_fee_per_gas().unwrap_or_default()),
                difficulty: header.difficulty(),
                prevrandao: header
                    .mix_hash()
                    .map(|hash| U256::from_be_bytes(hash.0))
                    .unwrap_or_default(),
                ext: DogeOSBlockExt {
                    prevrandao_present: header.mix_hash().is_some(),
                },
                ..Default::default()
            },
            self.chain_spec().chain().id(),
        ))
    }

    fn next_evm_env(
        &self,
        parent: &Header,
        attributes: &Self::NextBlockEnvCtx,
    ) -> Result<ScrollEvmEnv, Self::Error> {
        let number = parent.number() + 1;
        let spec_id = self.spec_id_at_timestamp_and_number(attributes.timestamp, number);
        let beneficiary = self
            .chain_spec()
            .chain_config()
            .fee_vault_address
            .unwrap_or(attributes.suggested_fee_recipient);
        Ok(ScrollEvmEnv::new(
            spec_id,
            BlockEnv {
                number: U256::from(number),
                beneficiary,
                timestamp: U256::from(attributes.timestamp),
                gas_limit: U256::from(attributes.gas_limit),
                basefee: U256::from(attributes.base_fee),
                difficulty: U256::ONE,
                prevrandao: U256::ZERO,
                ..Default::default()
            },
            self.chain_spec().chain().id(),
        ))
    }

    fn context_for_block<'a>(
        &self,
        block: &'a SealedBlock<Block<N::SignedTx>>,
    ) -> Result<ScrollBlockExecutionCtx, Self::Error>
    where
        Self: 'a,
    {
        Ok(ScrollBlockExecutionCtx {
            parent_hash: block.header().parent_hash(),
        })
    }

    fn context_for_next_block(
        &self,
        parent: &SealedHeader<Header>,
        _attributes: Self::NextBlockEnvCtx,
    ) -> Result<ScrollBlockExecutionCtx, Self::Error> {
        Ok(ScrollBlockExecutionCtx {
            parent_hash: parent.hash(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::seed;
    use alloy_consensus::{Signed, TxLegacy};
    use alloy_primitives::{Signature, TxKind};
    use alloy_rpc_types_engine::{ExecutionPayload, ExecutionPayloadSidecar, ExecutionPayloadV1};
    use dogeos_chainspec::{DOGEOS_CHIKYU, DOGEOS_MAINNET};
    use dogeos_reth_primitives::ScrollTransactionSigned;
    use evm2::{
        AccountInfo,
        evm::{CacheDB, EmptyDB},
    };
    use reth_evm::execute::Executor;
    use reth_primitives_traits::RecoveredBlock;

    #[test]
    fn kasei_boundary_is_shared_by_import_payload_and_block_building() {
        let activation = DOGEOS_MAINNET.genesis_timestamp() + 100;
        let mut genesis = DOGEOS_MAINNET.genesis().clone();
        genesis
            .config
            .extra_fields
            .insert("kaseiTime".into(), activation.into());
        let config =
            ScrollEvmConfig::dogeos(Arc::new(DogeosChainSpec::from_custom_genesis(genesis)));
        for (timestamp, expected) in [
            (activation - 1, ScrollSpecId::TSUKI_V2),
            (activation, ScrollSpecId::KASEI),
            (activation + 1, ScrollSpecId::KASEI),
        ] {
            let header = Header {
                timestamp,
                number: 2,
                ..Default::default()
            };
            assert_eq!(config.evm_env(&header).unwrap().spec, expected);
            let parent = Header {
                timestamp: timestamp - 1,
                number: 1,
                ..Default::default()
            };
            let attributes = ScrollNextBlockEnvAttributes {
                timestamp,
                suggested_fee_recipient: Address::ZERO,
                gas_limit: 30_000_000,
                base_fee: 1,
            };
            assert_eq!(
                config.next_evm_env(&parent, &attributes).unwrap().spec,
                expected
            );
            let payload = ExecutionData::from_block_unchecked(
                B256::ZERO,
                &Block::<ScrollTransactionSigned> {
                    header,
                    body: Default::default(),
                },
            );
            assert_eq!(config.evm_env_for_payload(&payload).unwrap().spec, expected);
        }
    }

    #[test]
    fn supported_mainnet_selects_tsuki_v2_at_genesis() {
        let config = ScrollEvmConfig::dogeos(DOGEOS_MAINNET.clone());
        for (timestamp, number) in [(0, 0), (DOGEOS_MAINNET.genesis_timestamp() + 1, 1)] {
            assert_eq!(
                config.spec_id_at_timestamp_and_number(timestamp, number),
                ScrollSpecId::TSUKI_V2
            );
        }
    }

    #[test]
    fn chikyu_selects_the_network_fork_at_each_boundary() {
        let config = ScrollEvmConfig::dogeos(DOGEOS_CHIKYU.clone());
        for (timestamp, expected) in [
            (1_785_892_970, ScrollSpecId::FEYNMAN),
            (1_790_030_799, ScrollSpecId::FEYNMAN),
            (1_790_030_800, ScrollSpecId::GALILEO),
            (1_790_030_899, ScrollSpecId::GALILEO),
            (1_790_030_900, ScrollSpecId::TSUKI),
            (1_790_030_901, ScrollSpecId::TSUKI),
            (
                dogeos_hardforks::CHIKYU_TSUKI_V2_TIMESTAMP - 1,
                ScrollSpecId::TSUKI,
            ),
            (
                dogeos_hardforks::CHIKYU_TSUKI_V2_TIMESTAMP,
                ScrollSpecId::TSUKI_V2,
            ),
        ] {
            assert_eq!(
                config.spec_id_at_timestamp_and_number(timestamp, 6_777_906),
                expected
            );
        }
    }

    /// Runs a recorded Chikyu header through the import hook and returns its verdict.
    fn import_hook_accepts(
        config: &ScrollEvmConfig<DogeosChainSpec>,
        row: &serde_json::Value,
        base_fee: u64,
    ) -> bool {
        let field = |name: &str| row[name].as_u64().expect(name);
        let parent = SealedHeader::seal_slow(Header {
            number: field("number") - 1,
            base_fee_per_gas: Some(field("parent_base_fee")),
            gas_used: field("parent_gas_used"),
            gas_limit: field("parent_gas_limit"),
            ..Default::default()
        });
        let child = Header {
            number: field("number"),
            timestamp: field("timestamp"),
            parent_hash: parent.hash(),
            base_fee_per_gas: Some(base_fee),
            ..Default::default()
        };
        let slot_101 = row["parent_slot_101"]
            .as_str()
            .and_then(|value| U256::from_str_radix(value.trim_start_matches("0x"), 16).ok())
            .expect("parent_slot_101");
        let mut db = CacheDB::new(EmptyDB::default());
        seed(
            &mut db,
            config
                .chain_spec()
                .config
                .l1_config
                .l2_system_config_address,
            Default::default(),
            Vec::from_iter([(U256::from(101), slot_101)]),
        );
        let env = config.evm_env(&child).unwrap();
        config
            .validate_block_pre_execution(&mut db, &env, parent.hash(), &parent)
            .is_ok()
    }

    #[test]
    fn chikyu_history_passes_the_import_hook_only_before_tsuki_v2() {
        let document: serde_json::Value =
            serde_json::from_str(include_str!("../testdata/chikyu-base-fee-history.json")).unwrap();
        let tsuki = document["tsuki_time"].as_u64().unwrap();
        assert_eq!(
            DOGEOS_CHIKYU.fork(DogeosHardfork::Tsuki),
            reth_chainspec::ForkCondition::Timestamp(tsuki)
        );
        let chikyu = ScrollEvmConfig::dogeos(DOGEOS_CHIKYU.clone());
        let forced = ScrollEvmConfig::dogeos(Arc::new(
            dogeos_chainspec::DogeosChainSpecBuilder::dogeos_chikyu()
                .with_fork(
                    DogeosHardfork::TsukiV2,
                    reth_chainspec::ForkCondition::Timestamp(tsuki),
                )
                .build(DOGEOS_CHIKYU.config),
        ));

        let vectors = document["vectors"].as_array().unwrap();
        let mut rejected_when_forced = 0;
        for row in vectors {
            let label = format!("block {} ({})", row["number"], row["note"]);
            let header_fee = row["base_fee"].as_u64().unwrap();
            let forced_fee = row["base_fee_under_tsuki_v2"].as_u64().unwrap();
            let timestamp = row["timestamp"].as_u64().unwrap();

            // The real schedule reproduces every recorded header.
            assert!(
                !DOGEOS_CHIKYU.is_tsuki_v2_active_at_timestamp(timestamp),
                "{label}"
            );
            assert!(import_hook_accepts(&chikyu, row, header_fee), "{label}");
            assert!(
                !import_hook_accepts(&chikyu, row, header_fee + 1),
                "{label}"
            );

            // TsukiV2 at Chikyu's Tsuki timestamp rejects history wherever the rule differs.
            assert_eq!(
                forced
                    .chain_spec()
                    .is_tsuki_v2_active_at_timestamp(timestamp),
                timestamp >= tsuki,
                "{label}"
            );
            assert_eq!(
                import_hook_accepts(&forced, row, header_fee),
                header_fee == forced_fee,
                "{label}"
            );
            assert!(import_hook_accepts(&forced, row, forced_fee), "{label}");
            if header_fee != forced_fee {
                rejected_when_forced += 1;
            }
        }
        // 8,295,087 (D48/E10) and 8,295,147 / 8,295,148 / 8,332,159 (the cap) among them.
        for number in [8_295_087, 8_295_147, 8_295_148, 8_332_159] {
            let row = vectors
                .iter()
                .find(|row| row["number"] == number)
                .unwrap_or_else(|| panic!("missing block {number}"));
            assert!(!import_hook_accepts(
                &forced,
                row,
                row["base_fee"].as_u64().unwrap()
            ));
        }
        for number in [8_295_147, 8_295_148, 8_332_159] {
            let row = vectors.iter().find(|row| row["number"] == number).unwrap();
            assert_eq!(
                row["base_fee"].as_u64(),
                Some(crate::PRE_TSUKI_V2_MAX_L2_BASE_FEE)
            );
        }
        assert!(rejected_when_forced >= 4);
    }

    #[test]
    fn mainnet_block_one_uses_tsuki_v2_fee_rules() {
        let config = ScrollEvmConfig::dogeos(DOGEOS_MAINNET.clone());
        // A full parent 1 gwei above the default overhead: D48/E10 grows the excess by 9/48.
        let parent = SealedHeader::seal_slow(Header {
            timestamp: DOGEOS_MAINNET.genesis_timestamp(),
            gas_limit: 30_000_000,
            gas_used: 30_000_000,
            base_fee_per_gas: Some(1_015_680_000),
            ..Default::default()
        });
        let mut child = Header {
            number: 1,
            timestamp: DOGEOS_MAINNET.genesis_timestamp() + 1,
            parent_hash: parent.hash(),
            base_fee_per_gas: Some(1_203_180_000),
            ..Default::default()
        };
        let env = config.evm_env(&child).unwrap();
        assert_eq!(env.spec, ScrollSpecId::TSUKI_V2);
        config
            .validate_block_pre_execution(&mut EmptyDB::default(), &env, parent.hash(), &parent)
            .unwrap();

        // Above 10 gwei the 420,000 gwei cap applies, not the legacy one.
        let parent = SealedHeader::seal_slow(Header {
            base_fee_per_gas: Some(crate::PRE_TSUKI_V2_MAX_L2_BASE_FEE),
            ..parent.into_header()
        });
        child.parent_hash = parent.hash();
        child.base_fee_per_gas = Some(11_872_060_000);
        let env = config.evm_env(&child).unwrap();
        config
            .validate_block_pre_execution(&mut EmptyDB::default(), &env, parent.hash(), &parent)
            .unwrap();
    }

    #[test]
    fn import_hook_checks_the_fee_and_parent() {
        let config = ScrollEvmConfig::dogeos(DOGEOS_MAINNET.clone());
        let parent = SealedHeader::seal_slow(Header {
            gas_limit: 30_000_000,
            gas_used: 3_000_000,
            base_fee_per_gas: Some(1_015_680_000),
            ..Default::default()
        });
        let child = Header {
            number: 1,
            timestamp: 1,
            parent_hash: parent.hash(),
            base_fee_per_gas: parent.base_fee_per_gas,
            ..Default::default()
        };
        let mut env = config.evm_env(&child).unwrap();
        let mut db = EmptyDB::default();
        config
            .validate_block_pre_execution(&mut db, &env, parent.hash(), &parent)
            .unwrap();
        for fee in [1_015_679_999, 1_015_680_001] {
            env.block_env.basefee = U256::from(fee);
            assert!(matches!(
                config.validate_block_pre_execution(&mut db, &env, parent.hash(), &parent),
                Err(BlockExecutionError::Validation(_))
            ));
        }
        assert!(matches!(
            config.validate_block_pre_execution(&mut db, &env, B256::ZERO, &parent),
            Err(BlockExecutionError::Internal(_))
        ));
        let no_fee = SealedHeader::seal_slow(Header::default());
        assert!(matches!(
            config.validate_block_pre_execution(&mut db, &env, no_fee.hash(), &no_fee),
            Err(BlockExecutionError::Internal(_))
        ));
    }

    #[test]
    fn import_validation_uses_the_batch_pre_state() {
        const GAS_LIMIT: u64 = 30_000_000;
        const OLD: u64 = 100_000_000;
        const NEW: u64 = 200_000_000;
        let sender = Address::repeat_byte(0x55);
        let system_config = DOGEOS_MAINNET.config.l1_config.l2_system_config_address;
        let config = ScrollEvmConfig::dogeos(DOGEOS_MAINNET.clone());
        let mut db = CacheDB::new(EmptyDB::default());
        db.insert_account_info(
            &sender,
            AccountInfo {
                balance: U256::from(10u64).pow(U256::from(18u64)),
                ..Default::default()
            },
        );
        // SSTORE(101, calldata[0:32]); STOP.
        seed(
            &mut db,
            system_config,
            AccountInfo::default().with_code(evm2::bytecode::Bytecode::new_raw(
                [0x60, 0x00, 0x35, 0x60, 0x65, 0x55, 0x00].into(),
            )),
            Vec::from_iter([(U256::from(101), U256::from(OLD))]),
        );
        let genesis = SealedHeader::seal_slow(Header {
            gas_limit: GAS_LIMIT,
            gas_used: GAS_LIMIT,
            base_fee_per_gas: Some(OLD + 1_000_000_000),
            ..Default::default()
        });
        let fee_after = |parent: &SealedHeader<Header>, overhead| {
            crate::next_block_base_fee_with_overhead(
                &**DOGEOS_MAINNET,
                &crate::ScrollBaseFeeParent::from_header(parent.header()).unwrap(),
                overhead,
                parent.timestamp + 1,
            )
        };
        let first_fee = fee_after(&genesis, OLD);
        let tx = ScrollTransactionSigned::from(Signed::new_unchecked(
            TxLegacy {
                gas_price: first_fee.into(),
                gas_limit: 100_000,
                to: TxKind::Call(system_config),
                input: U256::from(NEW).to_be_bytes::<32>().into(),
                ..Default::default()
            },
            Signature::test_signature(),
            B256::ZERO,
        ));
        let first = RecoveredBlock::new_sealed(
            SealedBlock::seal_slow(Block::new(
                Header {
                    number: 1,
                    timestamp: 1,
                    parent_hash: genesis.hash(),
                    gas_limit: GAS_LIMIT,
                    base_fee_per_gas: Some(first_fee),
                    ..Default::default()
                },
                BlockBody {
                    transactions: vec![tx],
                    ..Default::default()
                },
            )),
            vec![sender],
        );
        let mut executor = config.batch_executor(db);
        executor
            .validate_block_pre_execution(&first, &genesis)
            .unwrap();
        let result = executor.execute_one(&first).unwrap();
        let parent = SealedHeader::seal_slow(Header {
            gas_used: result.gas_used,
            ..first.header().clone()
        });
        let fresh = fee_after(&parent, NEW);
        let stale = fee_after(&parent, OLD);
        assert_ne!(fresh, stale);
        let child = |fee| {
            RecoveredBlock::new_sealed(
                SealedBlock::seal_slow(Block::new(
                    Header {
                        number: 2,
                        timestamp: 2,
                        parent_hash: parent.hash(),
                        gas_limit: GAS_LIMIT,
                        base_fee_per_gas: Some(fee),
                        ..Default::default()
                    },
                    BlockBody::default(),
                )),
                Vec::new(),
            )
        };
        let wrong = child(stale);
        assert!(matches!(
            executor.validate_block_pre_execution(&wrong, &parent),
            Err(BlockExecutionError::Validation(_))
        ));
        let correct = child(fresh);
        executor
            .validate_block_pre_execution(&correct, &parent)
            .unwrap();
        executor.execute_one(&correct).unwrap();
        // Ordinary replay remains available without import validation or parent inputs.
        executor.execute_one(&wrong).unwrap();
    }

    #[test]
    fn engine_payload_uses_scroll_block_environment() {
        let config = ScrollEvmConfig::dogeos(DOGEOS_MAINNET.clone());
        let parent_hash = B256::repeat_byte(0x11);
        let payload_fee_recipient = Address::repeat_byte(0x22);
        let payload = ExecutionData::new(
            ExecutionPayload::V1(ExecutionPayloadV1 {
                parent_hash,
                fee_recipient: payload_fee_recipient,
                state_root: B256::ZERO,
                receipts_root: B256::ZERO,
                logs_bloom: alloy_primitives::Bloom::ZERO,
                prev_randao: B256::ZERO,
                block_number: 7,
                gas_limit: 30_000_000,
                gas_used: 0,
                timestamp: 9,
                extra_data: Bytes::new(),
                base_fee_per_gas: U256::from(10),
                block_hash: B256::ZERO,
                transactions: Vec::new(),
            }),
            ExecutionPayloadSidecar::default(),
        );

        let environment = config.evm_env_for_payload(&payload).unwrap();
        assert_eq!(environment.block_env.number, U256::from(7));
        assert_eq!(environment.block_env.timestamp, U256::from(9));
        assert_eq!(environment.block_env.gas_limit, U256::from(30_000_000));
        assert_eq!(environment.block_env.basefee, U256::from(10));
        assert_eq!(environment.block_env.difficulty, U256::ONE);
        assert_eq!(environment.block_env.prevrandao, U256::ZERO);
        assert_eq!(
            environment.block_env.beneficiary,
            DOGEOS_MAINNET
                .chain_config()
                .fee_vault_address
                .unwrap_or(payload_fee_recipient)
        );
        assert_eq!(
            config.context_for_payload(&payload).unwrap().parent_hash,
            parent_hash
        );
    }
}
