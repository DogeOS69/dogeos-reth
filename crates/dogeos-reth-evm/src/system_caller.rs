use crate::ScrollEvm;
use alloy_eips::eip2935::HISTORY_STORAGE_ADDRESS;
use alloy_primitives::B256;
use dogeos_evm2::{DogeOSTypes, SystemTx};
use dogeos_hardforks::DogeosHardforks;
use evm2::TxResultWithState;
use reth_evm::{BlockExecutionError, execute::map_handler_error};

/// Runs explicit DogeOS protocol calls. The executor owns accepting and notifying their writes.
#[derive(Debug)]
pub(crate) struct ScrollSystemCaller<Spec> {
    spec: Spec,
}

impl<Spec: DogeosHardforks> ScrollSystemCaller<Spec> {
    pub(crate) const fn new(spec: Spec) -> Self {
        Self { spec }
    }
    pub(crate) fn apply_blockhashes_contract_call(
        &mut self,
        parent_hash: B256,
        evm: &mut ScrollEvm<'_>,
    ) -> Result<Option<TxResultWithState<DogeOSTypes>>, BlockExecutionError> {
        if !self
            .spec
            .is_feynman_active_at_timestamp(evm.inner().block().timestamp.saturating_to())
            || evm.inner().block().number.is_zero()
        {
            return Ok(None);
        }
        evm.inner_mut()
            .system_call(SystemTx::new(HISTORY_STORAGE_ADDRESS, parent_hash.0.into()))
            .map(|executed| Some(executed.detach()))
            .map_err(map_handler_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ScrollEvmFactory, test_utils::env};
    use alloy_eips::eip2935::HISTORY_STORAGE_CODE;
    use alloy_primitives::U256;
    use dogeos_chainspec::DOGEOS_MAINNET;
    use dogeos_evm2::DogeOSSpecId;
    use dogeos_hardforks::{DogeosChainHardforks, DogeosHardfork, ForkCondition};
    use evm2::{AccountInfo, bytecode::Bytecode, evm::InMemoryDB};
    use reth_evm::Evm;

    fn history_db() -> InMemoryDB {
        let mut db = InMemoryDB::default();
        db.insert_account_info(
            &HISTORY_STORAGE_ADDRESS,
            AccountInfo::default()
                .with_nonce(1)
                .with_code(Bytecode::new_raw(HISTORY_STORAGE_CODE.clone())),
        );
        db
    }

    fn execute(
        evm: &mut ScrollEvm<'_>,
        caller: &mut ScrollSystemCaller<impl DogeosHardforks>,
        parent: B256,
    ) -> bool {
        if let Some(output) = caller.apply_blockhashes_contract_call(parent, evm).unwrap() {
            evm.commit_state(&output.pending_state);
            true
        } else {
            false
        }
    }

    #[test]
    fn skips_blockhash_call_before_feynman() {
        let mut caller = ScrollSystemCaller::new(DogeosChainHardforks::new([(
            DogeosHardfork::Feynman,
            ForkCondition::Timestamp(100),
        )]));
        let mut environment = env(DogeOSSpecId::FEYNMAN);
        environment.block_env.number = U256::ONE;
        environment.block_env.timestamp = U256::from(99);
        let mut evm = ScrollEvmFactory.create_evm(history_db(), environment);
        assert!(!execute(&mut evm, &mut caller, B256::repeat_byte(0x33)));
        assert_eq!(
            evm.state_db_mut()
                .get_storage(&HISTORY_STORAGE_ADDRESS, &U256::ZERO)
                .unwrap(),
            U256::ZERO
        );
    }

    #[test]
    fn stores_parent_hash_after_feynman() {
        let mut caller = ScrollSystemCaller::new(DogeosChainHardforks::mainnet());
        let mut environment = env(DogeOSSpecId::FEYNMAN);
        environment.block_env.number = U256::ONE;
        let mut evm = ScrollEvmFactory.create_evm(history_db(), environment);
        let hash = B256::repeat_byte(0x33);
        assert!(execute(&mut evm, &mut caller, hash));
        assert_eq!(
            B256::from(
                evm.state_db_mut()
                    .get_storage(&HISTORY_STORAGE_ADDRESS, &U256::ZERO)
                    .unwrap()
            ),
            hash
        );
        let system = alloy_eips::eip4788::SYSTEM_ADDRESS;
        assert_eq!(evm.state_db_mut().get_account(&system).unwrap(), None);
    }

    #[test]
    fn mainnet_genesis_history_account_stores_parent_hashes() {
        let account = &DOGEOS_MAINNET.genesis.alloc[&HISTORY_STORAGE_ADDRESS];
        let mut db = InMemoryDB::default();
        db.insert_account_info(
            &HISTORY_STORAGE_ADDRESS,
            AccountInfo::default()
                .with_nonce(account.nonce.unwrap_or_default())
                .with_code(Bytecode::new_raw(account.code.clone().unwrap())),
        );
        let mut caller = ScrollSystemCaller::new(DogeosChainHardforks::mainnet());
        let mut evm = ScrollEvmFactory.create_evm(db, env(DogeOSSpecId::TSUKI_V2));
        for number in 1..=2 {
            let hash = B256::repeat_byte(number as u8);
            let mut block = *evm.inner().block();
            block.number = U256::from(number);
            evm.inner_mut().set_block(block);
            assert!(execute(&mut evm, &mut caller, hash));
            assert_eq!(
                B256::from(
                    evm.state_db_mut()
                        .get_storage(&HISTORY_STORAGE_ADDRESS, &U256::from(number - 1))
                        .unwrap()
                ),
                hash
            );
        }
    }

    #[test]
    fn skips_blockhash_call_at_genesis() {
        let mut evm = ScrollEvmFactory.create_evm(history_db(), env(DogeOSSpecId::FEYNMAN));
        let mut caller = ScrollSystemCaller::new(DogeosChainHardforks::mainnet());
        assert!(!execute(&mut evm, &mut caller, B256::repeat_byte(0x33)));
        assert_eq!(
            evm.state_db_mut()
                .get_storage(&HISTORY_STORAGE_ADDRESS, &U256::ZERO)
                .unwrap(),
            U256::ZERO
        );
    }

    #[test]
    fn pre_block_state_skips_empty_transitions() {
        let mut db = history_db();
        let first = crate::transitions::apply_feynman_hard_fork(&mut db).unwrap();
        let second = crate::transitions::apply_feynman_hard_fork(&mut db).unwrap();
        assert_eq!(
            first
                .changes()
                .account_changes()
                .filter(|change| change.is_changed())
                .count(),
            1
        );
        assert!(second.is_empty());
    }
}
