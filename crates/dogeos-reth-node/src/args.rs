use crate::{CodeWitnessArgs, payload::DOGEOS_DEFAULT_PAYLOAD_SIZE_LIMIT};
use alloy_primitives::Address;
use dogeos_chainspec::{DOGEOS_DEV, DogeosChainSpec};
use dogeos_reth_rpc::DEFAULT_MIN_SUGGESTED_PRIORITY_FEE;
use reth_chainspec::EthChainSpec;

/// Scroll-compatible runtime policy exposed by the standalone DogeOS node.
#[derive(Clone, Debug, clap::Args, PartialEq, Eq)]
pub struct DogeosRollupArgs {
    /// Code witness limits shared by transaction admission and payload building.
    #[command(flatten)]
    pub code_witness: CodeWitnessArgs,

    /// Endpoint for the sequencer mempool.
    #[arg(long = "scroll.sequencer")]
    pub sequencer: Option<String>,

    /// Minimum suggested priority fee (tip) in wei.
    #[arg(
        long = "scroll.min-suggested-priority-fee",
        default_value_t = DEFAULT_MIN_SUGGESTED_PRIORITY_FEE
    )]
    pub min_suggested_priority_fee: u64,

    /// Maximum encoded transaction bytes selected for one payload.
    ///
    /// This local payload-builder limit can cause a pool-admitted transaction to be skipped if
    /// including it would exceed the payload limit. Raising it above the chain spec's
    /// `max_tx_payload_bytes_per_block` does not relax pool admission: the pool always rejects a
    /// transaction whose encoded size exceeds the chain-spec value.
    #[arg(
        long = "scroll.payload-size-limit",
        default_value_t = DOGEOS_DEFAULT_PAYLOAD_SIZE_LIMIT
    )]
    pub payload_size_limit: u64,

    /// Enables the inherited `scroll/1` RLPx sub-protocol.
    #[arg(long = "network.scroll-wire", default_value_t = true, action = clap::ArgAction::Set)]
    pub enable_scroll_wire: bool,

    /// Optional signer required for blocks received through `scroll/1`.
    #[arg(long = "network.valid-signer", value_name = "ADDRESS")]
    pub scroll_wire_signer: Option<Address>,
}

impl DogeosRollupArgs {
    /// Rejects an unauthenticated `scroll/1` importer on non-development chains.
    pub fn validate_for_chain(&self, chain_spec: &DogeosChainSpec) -> eyre::Result<()> {
        let is_dev = chain_spec.chain() == DOGEOS_DEV.chain();
        if self.enable_scroll_wire && self.scroll_wire_signer.is_none() && !is_dev {
            eyre::bail!(
                "--network.valid-signer is required when --network.scroll-wire=true on non-development chains"
            );
        }
        Ok(())
    }
}

impl Default for DogeosRollupArgs {
    fn default() -> Self {
        Self {
            code_witness: CodeWitnessArgs::default(),
            sequencer: None,
            min_suggested_priority_fee: DEFAULT_MIN_SUGGESTED_PRIORITY_FEE,
            payload_size_limit: DOGEOS_DEFAULT_PAYLOAD_SIZE_LIMIT,
            enable_scroll_wire: true,
            scroll_wire_signer: None,
        }
    }
}
