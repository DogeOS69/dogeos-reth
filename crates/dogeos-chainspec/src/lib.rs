//! Feynman+ DogeOS chain specifications.

#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

use alloc::{boxed::Box, sync::Arc, vec::Vec};
use alloy_chains::Chain;
use alloy_consensus::Header;
use alloy_eips::eip7840::BlobParams;
use alloy_genesis::Genesis;
use alloy_primitives::{B256, U256};
use derive_more::{Deref, Into};
use dogeos_hardforks::{DogeosHardfork, DogeosHardforks};
use reth_chainspec::{
    BaseFeeParams, BaseFeeParamsKind, ChainSpec, ChainSpecBuilder, DepositContract, EthChainSpec,
    EthereumHardforks, ForkFilter, ForkFilterKey, ForkId, Hardforks, Head,
};
use reth_ethereum_forks::{ChainHardforks, EthereumHardfork, ForkCondition, Hardfork};
use reth_network_peers::NodeRecord;
use reth_primitives_traits::SealedHeader;

#[cfg(not(feature = "std"))]
use once_cell::sync::Lazy as LazyLock;
#[cfg(feature = "std")]
use std::sync::LazyLock;

mod constants;
pub use constants::*;
mod genesis;
pub use genesis::{DogeosHardforkInfo, L1Config, ScrollChainConfig};

mod chikyu;
pub use chikyu::DOGEOS_CHIKYU;
mod dev;
pub use dev::DOGEOS_DEV;
mod dogeos;
pub use dogeos::DOGEOS_MAINNET;

pub use reth_chainspec::ChainSpecProvider;

/// Builder for a Feynman+ DogeOS chain specification.
#[derive(Debug, Default)]
pub struct DogeosChainSpecBuilder {
    inner: ChainSpecBuilder,
}

impl DogeosChainSpecBuilder {
    pub fn dogeos_mainnet() -> Self {
        Self::from_spec(&DOGEOS_MAINNET)
    }

    pub fn dogeos_chikyu() -> Self {
        Self::from_spec(&DOGEOS_CHIKYU)
    }

    pub fn dev() -> Self {
        Self::from_spec(&DOGEOS_DEV)
    }

    fn from_spec(spec: &DogeosChainSpec) -> Self {
        Self {
            inner: ChainSpecBuilder::default()
                .chain(spec.chain)
                .genesis(spec.genesis.clone())
                .with_forks(spec.hardforks.clone()),
        }
    }

    pub fn chain(mut self, chain: Chain) -> Self {
        self.inner = self.inner.chain(chain);
        self
    }

    /// Replaces the genesis document. Fork keys in the document (`tsukiTime`, `tsukiV2Time`,
    /// ...) are not read: forks come from the base spec and [`Self::with_fork`]. Use
    /// [`DogeosChainSpec::from_custom_genesis`] to take the schedule from the document.
    pub fn genesis(mut self, genesis: Genesis) -> Self {
        self.inner = self.inner.genesis(genesis);
        self
    }

    pub fn with_fork<H: Hardfork>(mut self, fork: H, condition: ForkCondition) -> Self {
        self.inner = self.inner.with_fork(fork, condition);
        self
    }

    pub fn build(self, config: ScrollChainConfig) -> DogeosChainSpec {
        let inner = self.inner.build();
        build_spec_with_hardforks(inner.genesis, config, inner.hardforks, Some(inner.chain))
    }
}

/// Returns the chain-specific sequencer configuration.
pub trait ChainConfig {
    type Config;
    fn chain_config(&self) -> &Self::Config;
}

impl<T> ChainConfig for Arc<T>
where
    T: ChainConfig + ?Sized,
{
    type Config = T::Config;

    fn chain_config(&self) -> &Self::Config {
        (**self).chain_config()
    }
}

/// DogeOS Reth chain spec with the inherited external Scroll genesis fields.
#[derive(Debug, Clone, Deref, Into, PartialEq, Eq)]
pub struct DogeosChainSpec {
    #[deref]
    pub inner: ChainSpec,
    pub config: ScrollChainConfig,
}

impl DogeosChainSpec {
    /// Creates a chain spec with its inherited Scroll configuration.
    pub const fn new(inner: ChainSpec, config: ScrollChainConfig) -> Self {
        Self { inner, config }
    }

    /// Builds a supported Feynman+ custom chain from its genesis document.
    pub fn from_custom_genesis(genesis: Genesis) -> Self {
        let config = ScrollChainConfig::try_from(&genesis.config.extra_fields)
            .expect("custom DogeOS genesis must contain a valid inherited scroll config");
        let dogeos_forks = DogeosHardforkInfo::try_from(&genesis.config.extra_fields)
            .expect("custom DogeOS genesis hardfork timestamps must be valid")
            .activation_schedule();
        build_spec(genesis, config, dogeos_forks, None)
    }

    /// Preserve legacy peer compatibility through Tsuki; only later timestamp forks contribute.
    fn fork_filter_keys(&self) -> impl Iterator<Item = ForkFilterKey> + '_ {
        // An unscheduled Tsuki provides no timestamp boundary for subsequent forks.
        let tsuki = self.fork(DogeosHardfork::Tsuki).as_timestamp();
        self.forks_iter()
            .filter_map(move |(_, condition)| match condition {
                ForkCondition::Block(block)
                | ForkCondition::TTD {
                    fork_block: Some(block),
                    ..
                } => Some(ForkFilterKey::Block(block)),
                ForkCondition::Timestamp(time)
                    if tsuki.is_some_and(|tsuki| time > tsuki)
                        && time > self.genesis_timestamp() =>
                {
                    Some(ForkFilterKey::Time(time))
                }
                _ => None,
            })
    }
}

impl ChainConfig for DogeosChainSpec {
    type Config = ScrollChainConfig;

    fn chain_config(&self) -> &Self::Config {
        &self.config
    }
}

impl EthChainSpec for DogeosChainSpec {
    type Header = Header;

    fn chain(&self) -> Chain {
        self.inner.chain()
    }
    fn base_fee_params_at_timestamp(&self, timestamp: u64) -> BaseFeeParams {
        self.inner.base_fee_params_at_timestamp(timestamp)
    }
    fn blob_params_at_timestamp(&self, timestamp: u64) -> Option<BlobParams> {
        self.inner.blob_params_at_timestamp(timestamp)
    }
    fn deposit_contract(&self) -> Option<&DepositContract> {
        self.inner.deposit_contract()
    }
    fn genesis_hash(&self) -> B256 {
        self.inner.genesis_hash()
    }
    fn prune_delete_limit(&self) -> usize {
        self.inner.prune_delete_limit()
    }
    fn display_hardforks(&self) -> Box<dyn alloc::fmt::Display> {
        Box::new(self.inner.display_hardforks())
    }
    fn genesis_header(&self) -> &Header {
        self.inner.genesis_header()
    }
    fn genesis(&self) -> &Genesis {
        self.inner.genesis()
    }
    fn bootnodes(&self) -> Option<Vec<NodeRecord>> {
        self.inner.bootnodes()
    }
    fn final_paris_total_difficulty(&self) -> Option<U256> {
        self.inner.final_paris_total_difficulty()
    }
}

impl Hardforks for DogeosChainSpec {
    fn fork<H: Hardfork>(&self, fork: H) -> ForkCondition {
        self.inner.fork(fork)
    }
    fn forks_iter(&self) -> impl Iterator<Item = (&dyn Hardfork, ForkCondition)> {
        self.inner.forks_iter()
    }
    fn fork_id(&self, head: &Head) -> ForkId {
        // ForkFilter sorts and deduplicates activation keys, keeping announcements and peer
        // validation consistent even when the spec's forks were inserted out of order.
        self.fork_filter(*head).current()
    }
    fn latest_fork_id(&self) -> ForkId {
        self.fork_id(&Head {
            number: u64::MAX,
            timestamp: u64::MAX,
            ..Default::default()
        })
    }
    fn fork_filter(&self, head: Head) -> ForkFilter {
        ForkFilter::new(
            head,
            self.genesis_hash(),
            self.genesis_timestamp(),
            self.fork_filter_keys(),
        )
    }
}

impl EthereumHardforks for DogeosChainSpec {
    fn ethereum_fork_activation(&self, fork: EthereumHardfork) -> ForkCondition {
        // Reth uses Bogota to gate frame transaction admission. Execution still selects the
        // DogeOS Kasei overlay, without enabling intervening Ethereum forks.
        if fork == EthereumHardfork::Bogota {
            return self.fork(DogeosHardfork::Kasei);
        }
        self.fork(fork)
    }
}

impl DogeosHardforks for DogeosChainSpec {
    fn dogeos_fork_activation(&self, fork: DogeosHardfork) -> ForkCondition {
        self.fork(fork)
    }
}

impl From<Genesis> for DogeosChainSpec {
    fn from(genesis: Genesis) -> Self {
        Self::from_custom_genesis(genesis)
    }
}

pub(crate) fn build_spec(
    genesis: Genesis,
    config: ScrollChainConfig,
    dogeos_forks: impl IntoIterator<Item = (DogeosHardfork, ForkCondition)>,
    chain_override: Option<Chain>,
) -> DogeosChainSpec {
    build_spec_with_hardforks(
        genesis,
        config,
        feynman_hardforks(dogeos_forks),
        chain_override,
    )
}

/// Shared construction for built-in specs, custom genesis documents, and the builder.
/// DogeOS headers omit Ethereum withdrawals even when Shanghai rules are active.
fn build_spec_with_hardforks(
    genesis: Genesis,
    config: ScrollChainConfig,
    hardforks: ChainHardforks,
    chain_override: Option<Chain>,
) -> DogeosChainSpec {
    let chain = chain_override.unwrap_or_else(|| Chain::from_id(genesis.config.chain_id));
    let header = make_genesis_header(&genesis);
    let genesis_header = SealedHeader::new_unhashed(header);

    DogeosChainSpec {
        inner: ChainSpec {
            chain,
            genesis_header,
            genesis,
            hardforks,
            base_fee_params: BaseFeeParamsKind::Variable(
                alloc::vec![
                    (
                        DogeosHardfork::Feynman.boxed(),
                        DOGEOS_BASE_FEE_PARAMS_FEYNMAN,
                    ),
                    (
                        DogeosHardfork::TsukiV2.boxed(),
                        DOGEOS_BASE_FEE_PARAMS_TSUKI
                    ),
                ]
                .into(),
            ),
            paris_block_and_final_difficulty: Some((0, U256::ZERO)),
            ..Default::default()
        },
        config,
    }
}

fn feynman_hardforks(
    dogeos_forks: impl IntoIterator<Item = (DogeosHardfork, ForkCondition)>,
) -> ChainHardforks {
    let mut forks: Vec<(Box<dyn Hardfork>, ForkCondition)> = alloc::vec![
        (EthereumHardfork::Frontier.boxed(), ForkCondition::Block(0)),
        (EthereumHardfork::Homestead.boxed(), ForkCondition::Block(0)),
        (EthereumHardfork::Tangerine.boxed(), ForkCondition::Block(0)),
        (
            EthereumHardfork::SpuriousDragon.boxed(),
            ForkCondition::Block(0)
        ),
        (EthereumHardfork::Byzantium.boxed(), ForkCondition::Block(0)),
        (
            EthereumHardfork::Constantinople.boxed(),
            ForkCondition::Block(0)
        ),
        (
            EthereumHardfork::Petersburg.boxed(),
            ForkCondition::Block(0)
        ),
        (EthereumHardfork::Istanbul.boxed(), ForkCondition::Block(0)),
        (EthereumHardfork::Berlin.boxed(), ForkCondition::Block(0)),
        (EthereumHardfork::London.boxed(), ForkCondition::Block(0)),
        (
            EthereumHardfork::Shanghai.boxed(),
            ForkCondition::Timestamp(0)
        ),
    ];
    forks.extend(
        dogeos_forks
            .into_iter()
            .map(|(fork, condition)| (Box::new(fork) as Box<dyn Hardfork>, condition)),
    );
    ChainHardforks::new(forks)
}

fn make_genesis_header(genesis: &Genesis) -> Header {
    Header {
        gas_limit: genesis.gas_limit,
        difficulty: genesis.difficulty,
        nonce: genesis.nonce.into(),
        extra_data: genesis.extra_data.clone(),
        state_root: reth_trie_common::root::state_root_ref_unhashed(&genesis.alloc),
        timestamp: genesis.timestamp,
        mix_hash: genesis.mix_hash,
        beneficiary: genesis.coinbase,
        base_fee_per_gas: Some(
            genesis
                .base_fee_per_gas
                .unwrap_or_default()
                .try_into()
                .expect("base fee should fit in u64"),
        ),
        withdrawals_root: None,
        parent_beacon_block_root: None,
        blob_gas_used: None,
        excess_blob_gas: None,
        requests_hash: None,
        block_access_list_hash: None,
        slot_number: None,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reth_chainspec::ForkHash;

    #[test]
    fn kasei_custom_genesis_tracks_activation_fork_id_and_roundtrip() {
        let mut genesis = DOGEOS_MAINNET.genesis().clone();
        let activation = genesis.timestamp + 100;
        genesis
            .config
            .extra_fields
            .insert("kaseiTime".into(), activation.into());
        let spec = DogeosChainSpec::from_custom_genesis(genesis);
        assert_eq!(spec.genesis_hash(), DOGEOS_MAINNET.genesis_hash());
        assert!(!spec.is_kasei_active_at_timestamp(activation - 1));
        assert!(spec.is_kasei_active_at_timestamp(activation));
        assert!(spec.is_kasei_active_at_timestamp(activation + 1));
        let base = ForkHash::from(spec.genesis_hash());
        for (timestamp, expected) in [
            (
                activation - 1,
                ForkId {
                    hash: base,
                    next: activation,
                },
            ),
            (
                activation,
                ForkId {
                    hash: base + activation,
                    next: 0,
                },
            ),
        ] {
            assert_eq!(
                spec.fork_id(&Head {
                    number: 1,
                    timestamp,
                    ..Default::default()
                }),
                expected
            );
            assert_eq!(
                spec.base_fee_params_at_timestamp(timestamp),
                DOGEOS_BASE_FEE_PARAMS_TSUKI
            );
        }
        let roundtrip: Genesis =
            serde_json::from_str(&serde_json::to_string(spec.genesis()).unwrap()).unwrap();
        assert_eq!(DogeosChainSpec::from_custom_genesis(roundtrip), spec);
    }

    #[test]
    fn builtin_kasei_stays_unscheduled_and_builder_can_override_it() {
        for (builder, original) in [
            (DogeosChainSpecBuilder::dev(), &**DOGEOS_DEV),
            (DogeosChainSpecBuilder::dogeos_mainnet(), &**DOGEOS_MAINNET),
            (DogeosChainSpecBuilder::dogeos_chikyu(), &**DOGEOS_CHIKYU),
        ] {
            assert_eq!(original.fork(DogeosHardfork::Kasei), ForkCondition::Never);
            assert!(!original.is_kasei_active_at_timestamp(u64::MAX));
            let activation = dogeos_hardforks::CHIKYU_TSUKI_V2_TIMESTAMP + 100;
            let configured = builder
                .with_fork(DogeosHardfork::Kasei, ForkCondition::Timestamp(activation))
                .build(original.config);
            assert!(!configured.is_kasei_active_at_timestamp(activation - 1));
            assert!(configured.is_kasei_active_at_timestamp(activation));
        }
    }

    #[test]
    fn mainnet_builder_matches_builtin_spec() {
        let spec = DogeosChainSpecBuilder::dogeos_mainnet().build(DOGEOS_MAINNET.config);
        assert_eq!(spec.genesis_hash(), DOGEOS_MAINNET.genesis_hash());
        assert_eq!(spec, **DOGEOS_MAINNET);
    }

    #[test]
    fn supported_specs_are_feynman_baseline_without_withdrawals() {
        for spec in [&*DOGEOS_MAINNET, &*DOGEOS_CHIKYU, &*DOGEOS_DEV] {
            assert!(spec.is_feynman_active_at_timestamp(0));
            assert!(spec.genesis_header().base_fee_per_gas.is_some());
        }
        assert!(DOGEOS_MAINNET.is_tsuki_active_at_timestamp(0));
        assert!(DOGEOS_DEV.is_tsuki_active_at_timestamp(0));
        assert!(!DOGEOS_CHIKYU.is_tsuki_active_at_timestamp(0));
        assert!(DOGEOS_CHIKYU.is_tsuki_active_at_timestamp(u64::MAX));
    }

    #[test]
    fn ethereum_baseline_never_passes_shanghai() {
        // DogeOS forks own every rule after Shanghai; the transaction pool enables Prague's pool
        // rules itself. A scheduled Ethereum fork would silently change both.
        let mut genesis: Genesis =
            serde_json::from_str(include_str!("../res/genesis/dogeos.json")).unwrap();
        genesis.config.cancun_time = Some(0);
        genesis.config.prague_time = Some(0);
        genesis.config.osaka_time = Some(0);
        let custom = DogeosChainSpec::from_custom_genesis(genesis);
        for spec in [&**DOGEOS_MAINNET, &**DOGEOS_CHIKYU, &**DOGEOS_DEV, &custom] {
            assert!(spec.is_shanghai_active_at_timestamp(0));
            for fork in [
                EthereumHardfork::Cancun,
                EthereumHardfork::Prague,
                EthereumHardfork::Osaka,
            ] {
                assert_eq!(spec.ethereum_fork_activation(fork), ForkCondition::Never);
            }
        }
    }

    #[test]
    fn custom_genesis_rejects_unknown_scroll_fields() {
        for document in [
            include_str!("../res/genesis/dogeos.json"),
            include_str!("../res/genesis/chikyu_dogeos.json"),
        ] {
            let genesis: Genesis = serde_json::from_str(document).unwrap();
            DogeosChainSpec::from_custom_genesis(genesis.clone());

            for (key, value) in [
                ("l1DataFeeBufferCheck", serde_json::json!(false)),
                ("l1DataFeeBufferCheck", serde_json::json!(true)),
                ("unknownPolicy", serde_json::json!(true)),
            ] {
                let mut invalid = genesis.clone();
                invalid.config.extra_fields.get_mut("scroll").unwrap()[key] = value;
                assert!(
                    std::panic::catch_unwind(|| DogeosChainSpec::from_custom_genesis(invalid))
                        .is_err(),
                    "custom genesis must reject unknown Scroll field {key}"
                );
            }
        }
    }

    #[test]
    fn base_fee_params_switch_from_feynman_at_tsuki_v2() {
        let feynman = BaseFeeParams::new(8, 2);
        let tsuki = BaseFeeParams::new(48, 10);
        assert_eq!(DOGEOS_BASE_FEE_PARAMS_FEYNMAN, feynman);
        assert_eq!(DOGEOS_BASE_FEE_PARAMS_TSUKI, tsuki);

        // TsukiV2 from genesis.
        for spec in [&*DOGEOS_MAINNET, &*DOGEOS_DEV] {
            assert!(spec.is_tsuki_v2_active_at_timestamp(0));
            assert_eq!(spec.base_fee_params_at_timestamp(0), tsuki);
            assert_eq!(spec.base_fee_params_at_timestamp(u64::MAX), tsuki);
        }

        // Chikyu keeps D8/E2 through its Tsuki history until the TsukiV2 placeholder.
        let tsuki_v2 = dogeos_hardforks::CHIKYU_TSUKI_V2_TIMESTAMP;
        for timestamp in [0, 1_790_030_900, tsuki_v2 - 1] {
            assert_eq!(
                DOGEOS_CHIKYU.base_fee_params_at_timestamp(timestamp),
                feynman
            );
        }
        assert_eq!(DOGEOS_CHIKYU.base_fee_params_at_timestamp(tsuki_v2), tsuki);

        // TsukiV2 activated after Tsuki, after genesis.
        for (tsuki_v2_time, switch) in [(40, 40), (100, 100)] {
            let spec = DogeosChainSpec::from_custom_genesis(genesis_with_tsuki_v2_time(
                40,
                tsuki_v2_time.into(),
            ));
            assert!(spec.is_tsuki_active_at_timestamp(40));
            assert_eq!(spec.base_fee_params_at_timestamp(39), feynman);
            assert_eq!(spec.base_fee_params_at_timestamp(switch - 1), feynman);
            assert_eq!(spec.base_fee_params_at_timestamp(switch), tsuki);
            assert_eq!(spec.base_fee_params_at_timestamp(u64::MAX), tsuki);
        }
    }

    /// A Chikyu-derived custom genesis with Feynman at 10, Galileo and GalileoV2 at 20, and the
    /// given Tsuki and TsukiV2 times.
    fn genesis_with_tsuki_v2_time(tsuki: u64, tsuki_v2: serde_json::Value) -> Genesis {
        let mut genesis: Genesis =
            serde_json::from_str(include_str!("../res/genesis/chikyu_dogeos.json")).unwrap();
        for (field, value) in [
            ("feynmanTime", 10.into()),
            ("galileoTime", 20.into()),
            ("galileoV2Time", 20.into()),
            ("tsukiTime", tsuki.into()),
            ("tsukiV2Time", tsuki_v2),
        ] {
            genesis.config.extra_fields.insert(field.into(), value);
        }
        genesis
    }

    #[test]
    fn tsuki_v2_after_tsuki_preserves_history_and_changes_fork_id() {
        let mut genesis = DOGEOS_MAINNET.genesis().clone();
        let tsuki = genesis.timestamp + 40;
        let activation = genesis.timestamp + 100;
        genesis
            .config
            .extra_fields
            .insert("tsukiTime".into(), tsuki.into());
        genesis
            .config
            .extra_fields
            .insert("tsukiV2Time".into(), activation.into());
        let spec = DogeosChainSpec::from_custom_genesis(genesis);
        assert!(spec.is_tsuki_active_at_timestamp(tsuki));
        for timestamp in [tsuki - 1, tsuki, activation - 1] {
            assert!(!spec.is_tsuki_v2_active_at_timestamp(timestamp));
            assert_eq!(
                spec.base_fee_params_at_timestamp(timestamp),
                DOGEOS_BASE_FEE_PARAMS_FEYNMAN
            );
        }
        for timestamp in [activation, activation + 1, u64::MAX] {
            assert!(spec.is_tsuki_v2_active_at_timestamp(timestamp));
            assert_eq!(
                spec.base_fee_params_at_timestamp(timestamp),
                DOGEOS_BASE_FEE_PARAMS_TSUKI
            );
        }
        // The new key is configuration only: the genesis block is unchanged.
        assert_eq!(spec.genesis_hash(), DOGEOS_MAINNET.genesis_hash());
        let head = Head {
            number: 1,
            timestamp: activation - 1,
            ..Default::default()
        };
        let base = ForkHash::from(spec.genesis_hash());
        assert_eq!(
            spec.fork_id(&head),
            ForkId {
                hash: base,
                next: activation
            }
        );
        assert_eq!(
            spec.fork_id(&Head {
                timestamp: activation,
                ..head
            }),
            ForkId {
                hash: base + activation,
                next: 0
            }
        );
        let round_trip: Genesis =
            serde_json::from_str(&serde_json::to_string(spec.genesis()).unwrap()).unwrap();
        assert_eq!(DogeosChainSpec::from_custom_genesis(round_trip), spec);
    }

    #[test]
    fn custom_genesis_rejects_missing_early_or_retired_tsuki_v2_configuration() {
        let reject = |genesis: Genesis, reason: &str| {
            assert!(
                std::panic::catch_unwind(|| DogeosChainSpec::from_custom_genesis(genesis)).is_err(),
                "{reason}"
            );
        };
        for document in [
            include_str!("../res/genesis/dogeos.json"),
            include_str!("../res/genesis/chikyu_dogeos.json"),
        ] {
            let genesis: Genesis = serde_json::from_str(document).unwrap();
            DogeosChainSpec::from_custom_genesis(genesis.clone());

            let mut missing = genesis.clone();
            missing.config.extra_fields.remove("tsukiV2Time");
            reject(missing, "missing tsukiV2Time with tsukiTime set");

            let mut null = genesis.clone();
            null.config
                .extra_fields
                .insert("tsukiV2Time".into(), serde_json::Value::Null);
            reject(null, "null tsukiV2Time with tsukiTime set");

            for value in [serde_json::Value::Null, 0.into(), u64::MAX.into()] {
                let mut retired = genesis.clone();
                retired
                    .config
                    .extra_fields
                    .insert("tsukiFeeParamsTime".into(), value);
                reject(retired, "retired tsukiFeeParamsTime");
            }
        }
        reject(
            genesis_with_tsuki_v2_time(40, 39.into()),
            "tsukiV2Time before tsukiTime",
        );
        reject(
            genesis_with_tsuki_v2_time(40, true.into()),
            "non-integer tsukiV2Time",
        );
        let mut without_tsuki = genesis_with_tsuki_v2_time(40, 40.into());
        without_tsuki.config.extra_fields.remove("tsukiTime");
        reject(without_tsuki, "tsukiV2Time without tsukiTime");
    }

    #[test]
    fn absent_tsuki_and_tsuki_v2_keep_feynman_fee_params() {
        let mut genesis = genesis_with_tsuki_v2_time(40, 40.into());
        genesis.config.extra_fields.remove("tsukiTime");
        genesis.config.extra_fields.remove("tsukiV2Time");
        let spec = DogeosChainSpec::from_custom_genesis(genesis);
        assert_eq!(spec.fork(DogeosHardfork::TsukiV2), ForkCondition::Never);
        assert_eq!(
            spec.base_fee_params_at_timestamp(u64::MAX),
            DOGEOS_BASE_FEE_PARAMS_FEYNMAN
        );
    }

    #[test]
    fn builders_carry_tsuki_v2_and_accept_an_override() {
        for (builder, original) in [
            (DogeosChainSpecBuilder::dev(), &**DOGEOS_DEV),
            (DogeosChainSpecBuilder::dogeos_mainnet(), &**DOGEOS_MAINNET),
            (DogeosChainSpecBuilder::dogeos_chikyu(), &**DOGEOS_CHIKYU),
        ] {
            let spec = builder.build(original.config);
            assert_eq!(
                spec.fork(DogeosHardfork::TsukiV2),
                original.fork(DogeosHardfork::TsukiV2)
            );
            assert_eq!(&spec, original);
        }
        let activation = DOGEOS_DEV.genesis_timestamp() + 100;
        let spec = DogeosChainSpecBuilder::dev()
            .with_fork(
                DogeosHardfork::TsukiV2,
                ForkCondition::Timestamp(activation),
            )
            .build(DOGEOS_DEV.config);
        assert_eq!(
            spec.base_fee_params_at_timestamp(activation - 1),
            DOGEOS_BASE_FEE_PARAMS_FEYNMAN
        );
        assert_eq!(
            spec.base_fee_params_at_timestamp(activation),
            DOGEOS_BASE_FEE_PARAMS_TSUKI
        );
    }

    #[test]
    fn chikyu_genesis_hash_and_config_match_the_network_document() {
        let genesis: Genesis =
            serde_json::from_str(include_str!("../res/genesis/chikyu_dogeos.json")).unwrap();
        let expected = alloy_primitives::b256!(
            "f9f7c524dce38b51a4d28ec2f18680773e5ba9d3f5f430d0e05f92cfeb65b1bc"
        );
        assert_eq!(make_genesis_header(&genesis).hash_slow(), expected);
        assert_eq!(DOGEOS_CHIKYU_GENESIS_HASH, expected);
        assert_eq!(DOGEOS_CHIKYU.genesis_hash(), expected);
        assert_eq!(DOGEOS_CHIKYU.genesis_header().hash_slow(), expected);
        assert_eq!(DOGEOS_CHIKYU.config.l1_config.l1_chain_id, 111_111);
        assert_eq!(ScrollChainConfig::dogeos_chikyu(), DOGEOS_CHIKYU.config);
        assert_eq!(
            DogeosChainSpec::from_custom_genesis(genesis),
            **DOGEOS_CHIKYU,
            "Chikyu JSON and built-in specs must be identical"
        );
        assert_eq!(
            DogeosChainSpecBuilder::dogeos_chikyu().build(DOGEOS_CHIKYU.config),
            **DOGEOS_CHIKYU,
            "rebuilding Chikyu must preserve its computed hash and configuration"
        );
    }

    #[test]
    fn chikyu_hardforks_match_the_network_document() {
        for (fork, timestamp) in [
            (DogeosHardfork::Feynman, 0),
            (DogeosHardfork::Galileo, 1_790_030_800),
            (DogeosHardfork::GalileoV2, 1_790_030_800),
            (DogeosHardfork::Tsuki, 1_790_030_900),
            (
                DogeosHardfork::TsukiV2,
                dogeos_hardforks::CHIKYU_TSUKI_V2_TIMESTAMP,
            ),
        ] {
            assert_eq!(
                DOGEOS_CHIKYU.fork(fork),
                ForkCondition::Timestamp(timestamp)
            );
            if timestamp > 0 {
                assert!(!DOGEOS_CHIKYU.fork(fork).active_at_timestamp(timestamp - 1));
            }
            assert!(DOGEOS_CHIKYU.fork(fork).active_at_timestamp(timestamp));
        }
        let parsed = DogeosHardforkInfo::try_from(&DOGEOS_CHIKYU.genesis().config.extra_fields)
            .unwrap()
            .activation_schedule();
        assert_eq!(DogeosHardfork::chikyu(), parsed);
    }

    #[test]
    fn mainnet_genesis_hash_and_l1_config_match_the_frozen_document() {
        let genesis: Genesis =
            serde_json::from_str(include_str!("../res/genesis/dogeos.json")).unwrap();
        assert_eq!(
            make_genesis_header(&genesis).hash_slow(),
            DOGEOS_MAINNET_GENESIS_HASH
        );
        assert_eq!(DOGEOS_MAINNET.genesis_hash(), DOGEOS_MAINNET_GENESIS_HASH);
        assert_eq!(ScrollChainConfig::dogeos_mainnet(), DOGEOS_MAINNET.config);
        assert!(
            DogeosChainSpec::from_custom_genesis(genesis) == **DOGEOS_MAINNET,
            "mainnet JSON and built-in specs must be identical"
        );
    }

    #[test]
    fn mainnet_genesis_contains_canonical_history_account() {
        use alloy_eips::eip2935::{HISTORY_STORAGE_ADDRESS, HISTORY_STORAGE_CODE};

        let account = DOGEOS_MAINNET
            .genesis()
            .alloc
            .get(&HISTORY_STORAGE_ADDRESS)
            .expect("Feynman-at-genesis requires the EIP-2935 history account");
        assert_eq!(account.code.as_ref(), Some(&HISTORY_STORAGE_CODE));
        assert_eq!(account.nonce, Some(1));
        assert_eq!(account.balance, U256::ZERO);
        assert!(
            account
                .storage
                .as_ref()
                .is_none_or(|storage| storage.is_empty())
        );
    }

    #[test]
    fn mainnet_genesis_carries_hash_chain_l2_message_queue() {
        use alloy_primitives::{address, b256, keccak256};

        let account = DOGEOS_MAINNET
            .genesis()
            .alloc
            .get(&address!("5300000000000000000000000000000000000000"))
            .expect("mainnet genesis must predeploy L2MessageQueue");
        let code = account.code.as_ref().expect("L2MessageQueue has code");
        // Hash-chain runtime from scroll-contracts 419c693c; the withdrawal Merkle tree runtime
        // (1,608 bytes) must not come back.
        assert_eq!(code.len(), 1_215);
        assert_eq!(
            keccak256(code),
            b256!("baf761a1daac2df442f2a373c18f86cbb257d60ee9e62933e5ffa1c9088ab5af")
        );
    }

    #[test]
    fn supported_chain_ids_match_the_networks() {
        assert_eq!(DOGEOS_MAINNET.chain().id(), 1_122_005);
        assert_eq!(DOGEOS_CHIKYU.chain().id(), 0x5fdaf3);
        assert_eq!(DOGEOS_DEV.chain(), Chain::dev());
    }

    #[test]
    fn custom_genesis_preserves_dogeos_hardfork_boundaries() {
        let mut genesis: Genesis =
            serde_json::from_str(include_str!("../res/genesis/chikyu_dogeos.json")).unwrap();
        genesis
            .config
            .extra_fields
            .insert("feynmanTime".into(), 10.into());
        genesis
            .config
            .extra_fields
            .insert("galileoTime".into(), 20.into());
        genesis
            .config
            .extra_fields
            .insert("galileoV2Time".into(), 30.into());
        genesis
            .config
            .extra_fields
            .insert("tsukiTime".into(), 40.into());
        genesis
            .config
            .extra_fields
            .insert("tsukiV2Time".into(), 50.into());

        let spec = DogeosChainSpec::from_custom_genesis(genesis);
        assert!(!spec.is_feynman_active_at_timestamp(9));
        assert!(spec.is_feynman_active_at_timestamp(10));
        assert!(!spec.is_tsuki_active_at_timestamp(39));
        assert!(spec.is_tsuki_active_at_timestamp(40));
        assert!(!spec.is_tsuki_v2_active_at_timestamp(49));
        assert!(spec.is_tsuki_v2_active_at_timestamp(50));
    }

    #[test]
    fn timestamp_hardforks_through_tsuki_do_not_change_p2p_fork_compatibility() {
        let mut genesis: Genesis =
            serde_json::from_str(include_str!("../res/genesis/chikyu_dogeos.json")).unwrap();
        genesis.timestamp = 0;
        genesis
            .config
            .extra_fields
            .insert("feynmanTime".into(), 10.into());
        genesis
            .config
            .extra_fields
            .insert("galileoTime".into(), 20.into());
        genesis
            .config
            .extra_fields
            .insert("galileoV2Time".into(), 30.into());
        genesis
            .config
            .extra_fields
            .insert("tsukiTime".into(), 40.into());
        // TsukiV2 at the Tsuki timestamp is not counted either.
        genesis
            .config
            .extra_fields
            .insert("tsukiV2Time".into(), 40.into());

        let spec = DogeosChainSpec::from_custom_genesis(genesis);
        let expected_fork_id = ForkId {
            hash: ForkHash::from(spec.genesis_hash()),
            next: 0,
        };

        for timestamp in [0, 10, 20, 30, 40, u64::MAX] {
            let head = Head {
                number: 1,
                timestamp,
                ..Default::default()
            };
            assert_eq!(spec.fork_id(&head), expected_fork_id);
            assert_eq!(
                spec.fork_filter(head),
                ForkFilter::new(
                    head,
                    spec.genesis_hash(),
                    spec.genesis_timestamp(),
                    [ForkFilterKey::Block(0)],
                )
            );
        }

        assert!(!spec.is_feynman_active_at_timestamp(9));
        assert!(spec.is_feynman_active_at_timestamp(10));
        assert!(!spec.is_tsuki_active_at_timestamp(39));
        assert!(spec.is_tsuki_active_at_timestamp(40));
    }

    #[test]
    fn network_fork_ids_match_frozen_genesis() {
        // Mainnet and dev activate forks through TsukiV2 at genesis; Kasei is unscheduled.
        for (spec, hash) in [
            (
                &*DOGEOS_MAINNET,
                ForkHash::from(DOGEOS_MAINNET_GENESIS_HASH),
            ),
            (&*DOGEOS_DEV, ForkHash::from(DOGEOS_DEV.genesis_hash())),
        ] {
            let expected = ForkId { hash, next: 0 };
            for head in [
                Head {
                    timestamp: spec.genesis_timestamp(),
                    ..Default::default()
                },
                Head {
                    number: u64::MAX,
                    timestamp: u64::MAX,
                    ..Default::default()
                },
            ] {
                assert_eq!(spec.fork_id(&head), expected);
                assert_eq!(spec.fork_filter(head).current(), expected);
            }
            assert_eq!(spec.latest_fork_id(), expected);
        }

        // Chikyu's forks through Tsuki preserve the genesis-derived fork ID; TsukiV2 is the
        // first fork after Tsuki and changes it at its activation.
        let tsuki_v2 = dogeos_hardforks::CHIKYU_TSUKI_V2_TIMESTAMP;
        let base = ForkHash::from(DOGEOS_CHIKYU_GENESIS_HASH);
        for (timestamp, expected) in [
            (
                DOGEOS_CHIKYU.genesis_timestamp(),
                ForkId {
                    hash: base,
                    next: tsuki_v2,
                },
            ),
            (
                1_790_030_900,
                ForkId {
                    hash: base,
                    next: tsuki_v2,
                },
            ),
            (
                tsuki_v2 - 1,
                ForkId {
                    hash: base,
                    next: tsuki_v2,
                },
            ),
            (
                tsuki_v2,
                ForkId {
                    hash: base + tsuki_v2,
                    next: 0,
                },
            ),
            (
                u64::MAX,
                ForkId {
                    hash: base + tsuki_v2,
                    next: 0,
                },
            ),
        ] {
            let head = Head {
                number: 1,
                timestamp,
                ..Default::default()
            };
            assert_eq!(DOGEOS_CHIKYU.fork_id(&head), expected);
            assert_eq!(DOGEOS_CHIKYU.fork_filter(head).current(), expected);
        }
        assert_eq!(
            DOGEOS_CHIKYU.latest_fork_id(),
            ForkId {
                hash: base + tsuki_v2,
                next: 0,
            }
        );
    }

    /// Mainnet and dev schedule Tsuki at or before genesis, so the post-Tsuki cutoff excludes no
    /// timestamp that EIP-6122 counts. Their fork IDs and filters must equal those of reth's
    /// EIP-6122 `ChainSpec`, including for a fork one second after genesis, the earliest
    /// timestamp EIP-6122 counts.
    #[test]
    fn tsuki_at_or_before_genesis_matches_reth_eip6122_fork_ids() {
        for (name, network) in [("mainnet", &**DOGEOS_MAINNET), ("dev", &**DOGEOS_DEV)] {
            assert!(
                network
                    .fork(DogeosHardfork::Tsuki)
                    .as_timestamp()
                    .is_some_and(|tsuki| tsuki <= network.genesis_timestamp()),
                "{name} must schedule Tsuki at or before genesis"
            );
            let next_fork = network.genesis_timestamp() + 1;
            let mut with_next_fork = network.clone();
            with_next_fork
                .inner
                .hardforks
                .insert(EthereumHardfork::Osaka, ForkCondition::Timestamp(next_fork));

            for spec in [network, &with_next_fork] {
                for timestamp in [network.genesis_timestamp(), next_fork, u64::MAX] {
                    let head = Head {
                        number: 1,
                        timestamp,
                        ..Default::default()
                    };
                    assert_eq!(spec.fork_id(&head), spec.inner.fork_id(&head), "{name}");
                    assert_eq!(
                        spec.fork_filter(head),
                        spec.inner.fork_filter(head),
                        "{name}"
                    );
                }
                // Upstream's latest_fork_id assumes the last configured fork is scheduled.
                // Kasei is explicitly Never, so query its fork-ID oracle at the latest head.
                assert_eq!(
                    spec.latest_fork_id(),
                    spec.inner.fork_id(&Head {
                        number: u64::MAX,
                        timestamp: u64::MAX,
                        ..Default::default()
                    }),
                    "{name}"
                );
            }

            // The next fork is announced before activation and changes the hash at it.
            let base = ForkHash::from(network.genesis_hash());
            let before = Head {
                number: 1,
                timestamp: network.genesis_timestamp(),
                ..Default::default()
            };
            assert_eq!(
                with_next_fork.fork_id(&before),
                ForkId {
                    hash: base,
                    next: next_fork
                }
            );
            assert_eq!(
                with_next_fork.latest_fork_id(),
                ForkId {
                    hash: base + next_fork,
                    next: 0
                }
            );
        }
    }

    #[test]
    fn timestamp_forks_are_counted_strictly_after_tsuki_and_genesis() {
        for (genesis_time, tsuki_time, fork_time, counted) in [
            (0, 40, 30, false),
            (0, 40, 40, false),
            (0, 40, 60, true),
            (60, 40, 50, false),
            (60, 40, 60, false),
            (60, 40, 70, true),
        ] {
            let mut genesis: Genesis =
                serde_json::from_str(include_str!("../res/genesis/chikyu_dogeos.json")).unwrap();
            genesis.timestamp = genesis_time;
            // Fork times must ascend in fork order, so the moved fork is GalileoV2 up to Tsuki and
            // TsukiV2 after it.
            let moved = if fork_time > tsuki_time {
                "tsukiV2Time"
            } else {
                "galileoV2Time"
            };
            for (field, time) in [
                ("feynmanTime", 10),
                ("galileoTime", 20),
                ("galileoV2Time", 20),
                ("tsukiTime", tsuki_time),
                ("tsukiV2Time", tsuki_time),
                (moved, fork_time),
            ] {
                genesis
                    .config
                    .extra_fields
                    .insert(field.into(), time.into());
            }
            let spec = DogeosChainSpec::from_custom_genesis(genesis);
            let base = ForkHash::from(spec.genesis_hash());
            for timestamp in [
                genesis_time,
                fork_time - 1,
                fork_time,
                fork_time + 1,
                u64::MAX,
            ] {
                let head = Head {
                    number: 1,
                    timestamp,
                    ..Default::default()
                };
                let expected = ForkId {
                    hash: if counted && timestamp >= fork_time {
                        base + fork_time
                    } else {
                        base
                    },
                    next: if counted && timestamp < fork_time {
                        fork_time
                    } else {
                        0
                    },
                };
                assert_eq!(spec.fork_id(&head), expected);
                assert_eq!(spec.fork_filter(head).current(), expected);
            }
            assert_eq!(
                spec.latest_fork_id(),
                ForkId {
                    hash: if counted { base + fork_time } else { base },
                    next: 0,
                }
            );
        }
    }

    #[test]
    fn unscheduled_tsuki_and_empty_schedules_preserve_genesis_fork_id() {
        let mut spec = (**DOGEOS_CHIKYU).clone();
        spec.inner
            .hardforks
            .insert(DogeosHardfork::Tsuki, ForkCondition::Never);
        spec.inner
            .hardforks
            .insert(DogeosHardfork::TsukiV2, ForkCondition::Never);
        spec.inner.hardforks.insert(
            DogeosHardfork::GalileoV2,
            ForkCondition::Timestamp(u64::MAX),
        );
        let expected = ForkId {
            hash: ForkHash::from(spec.genesis_hash()),
            next: 0,
        };
        assert_eq!(spec.latest_fork_id(), expected);

        spec.inner.hardforks.remove(&DogeosHardfork::Tsuki);
        assert_eq!(spec.latest_fork_id(), expected);

        spec.inner.hardforks = ChainHardforks::default();
        assert_eq!(spec.latest_fork_id(), expected);
        assert_eq!(spec.fork_filter(Head::default()).current(), expected);
    }

    #[test]
    fn fork_ids_sort_and_deduplicate_block_and_timestamp_activations() {
        let time = DOGEOS_DEV.genesis_timestamp() + 100;
        let forks: Vec<(Box<dyn Hardfork>, ForkCondition)> = alloc::vec![
            (EthereumHardfork::Frontier.boxed(), ForkCondition::Block(0)),
            (
                EthereumHardfork::Homestead.boxed(),
                ForkCondition::Block(10)
            ),
            (EthereumHardfork::Berlin.boxed(), ForkCondition::Block(10)),
            (EthereumHardfork::London.boxed(), ForkCondition::Block(20)),
            (
                EthereumHardfork::Paris.boxed(),
                ForkCondition::TTD {
                    activation_block_number: 20,
                    fork_block: Some(20),
                    total_difficulty: U256::ZERO,
                }
            ),
            (DogeosHardfork::Tsuki.boxed(), ForkCondition::Timestamp(0)),
            (
                DogeosHardfork::Galileo.boxed(),
                ForkCondition::Timestamp(time)
            ),
            (
                DogeosHardfork::GalileoV2.boxed(),
                ForkCondition::Timestamp(time)
            ),
            (
                EthereumHardfork::Cancun.boxed(),
                ForkCondition::Timestamp(time + 100)
            ),
            (EthereumHardfork::Prague.boxed(), ForkCondition::Never),
        ];
        let mut ordered = (**DOGEOS_DEV).clone();
        ordered.inner.hardforks = ChainHardforks::new(forks.clone());
        let mut reversed = ordered.clone();
        reversed.inner.hardforks = ChainHardforks::new(forks.into_iter().rev().collect());
        let base = ForkHash::from(ordered.genesis_hash());
        for (number, timestamp, hash, next) in [
            (0, 0, base, 10),
            (10, 0, base + 10_u64, 20),
            (20, time - 1, base + 10_u64 + 20_u64, time),
            (20, time, base + 10_u64 + 20_u64 + time, time + 100),
            (
                20,
                time + 100,
                base + 10_u64 + 20_u64 + time + (time + 100),
                0,
            ),
        ] {
            let head = Head {
                number,
                timestamp,
                ..Default::default()
            };
            let expected = ForkId { hash, next };
            for spec in [&ordered, &reversed] {
                assert_eq!(spec.fork_id(&head), expected);
                assert_eq!(spec.fork_filter(head).current(), expected);
            }
        }
        let expected = ForkId {
            hash: base + 10_u64 + 20_u64 + time + (time + 100),
            next: 0,
        };
        assert_eq!(ordered.latest_fork_id(), expected);
        assert_eq!(reversed.latest_fork_id(), expected);
    }

    #[test]
    fn post_tsuki_filter_accepts_syncing_peers_and_rejects_stale_peers() {
        // Use a real Unix timestamp so the peer's untagged `next` is recognized as time-based.
        let time = 2_000_000_000;
        let spec = DogeosChainSpecBuilder::dev()
            .with_fork(DogeosHardfork::GalileoV2, ForkCondition::Timestamp(time))
            .build(ScrollChainConfig::dev());
        let base = ForkHash::from(spec.genesis_hash());
        let before = Head {
            number: 1,
            timestamp: time - 1,
            ..Default::default()
        };
        let after = Head {
            timestamp: time,
            ..before
        };
        let stale = ForkId {
            hash: base,
            next: 0,
        };
        let upcoming = ForkId {
            hash: base,
            next: time,
        };
        let activated = ForkId {
            hash: base + time,
            next: 0,
        };
        let mut filter = spec.fork_filter(before);
        assert_eq!(filter.current(), upcoming);
        assert!(filter.validate(stale).is_ok());
        assert!(filter.validate(activated).is_ok());

        assert!(filter.set_head(after).is_some());
        assert_eq!(filter.current(), activated);
        assert!(filter.validate(upcoming).is_ok());
        assert!(filter.validate(activated).is_ok());
        assert!(filter.validate(stale).is_err());
        assert!(filter.set_head(before).is_some());
        assert_eq!(filter.current(), upcoming);
    }
}
