//! Native Reth environment for DogeOS execution.

use dogeos_evm2::{DogeOSBlockEnv, DogeOSFactory, DogeOSSpecId, DogeOSTypes};
use evm2::{EvmFeatures, Version};
use reth_evm::{EvmEnv, EvmTransactionValidationGasRules, EvmTransactionValidationLimits};

/// Fork, gas configuration and block fields consumed by the guarded interpreter factory.
#[derive(Debug, Clone)]
pub struct ScrollEvmEnv {
    /// DogeOS fork selected by the network schedule.
    pub spec: DogeOSSpecId,
    /// Block environment. Blob and slot fields remain unused by DogeOS.
    pub block_env: DogeOSBlockEnv,
    /// DogeOS gas schedule and admission features.
    pub version: Version,
}

impl ScrollEvmEnv {
    /// Resolves DogeOS gas rules for the supplied fork and chain.
    pub fn new(spec: DogeOSSpecId, block_env: DogeOSBlockEnv, chain_id: u64) -> Self {
        Self {
            spec,
            block_env,
            version: *DogeOSFactory::new(chain_id)
                .execution_config(spec)
                .version(),
        }
    }
}

impl EvmEnv for ScrollEvmEnv {
    type EvmTypes = DogeOSTypes;
    fn spec_id(&self) -> DogeOSSpecId {
        self.spec
    }
    fn chain_id(&self) -> u64 {
        self.version.chain_id
    }
    fn block_env(&self) -> &DogeOSBlockEnv {
        &self.block_env
    }
    fn block_env_mut(&mut self) -> &mut DogeOSBlockEnv {
        &mut self.block_env
    }
    fn version(&self) -> &Version {
        &self.version
    }
    fn version_mut(&mut self) -> &mut Version {
        &mut self.version
    }
    fn block_base_fee(&self) -> u64 {
        self.block_env.basefee.saturating_to()
    }
    fn block_blob_base_fee(&self) -> u64 {
        0
    }
    fn transaction_validation_limits(&self) -> EvmTransactionValidationLimits {
        EvmTransactionValidationLimits {
            max_initcode_size: self.version.max_initcode_size,
            tx_gas_limit_cap: if self.version.tx_gas_limit_cap == u64::MAX {
                0
            } else {
                self.version.tx_gas_limit_cap
            },
        }
    }
    fn transaction_validation_gas_rules(&self) -> EvmTransactionValidationGasRules {
        EvmTransactionValidationGasRules {
            version: self.version,
        }
    }
    fn with_nonce_check_disabled(mut self) -> Self {
        self.version.features.remove(EvmFeatures::NONCE_CHECK);
        self
    }
    fn with_balance_check_disabled(mut self) -> Self {
        self.version.features.remove(EvmFeatures::BALANCE_CHECK);
        self
    }
}
