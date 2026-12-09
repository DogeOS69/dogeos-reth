use alloc::string::ToString;

use alloy_eips::eip2935::HISTORY_STORAGE_ADDRESS;
use alloy_evm::{
    Evm,
    block::{BlockExecutionError, BlockValidationError},
};
use alloy_primitives::B256;
use dogeos_hardforks::DogeosHardforks;
use revm::{
    DatabaseCommit,
    context::{Block, result::ResultAndState},
};

/// Executes protocol system calls. State notifications are emitted by the database commit hook.
#[derive(Debug)]
pub(crate) struct ScrollSystemCaller<Spec> {
    spec: Spec,
}

impl<Spec> ScrollSystemCaller<Spec> {
    pub(crate) const fn new(spec: Spec) -> Self {
        Self { spec }
    }
}

impl<Spec> ScrollSystemCaller<Spec>
where
    Spec: DogeosHardforks,
{
    /// Applies the pre-block call to the EIP-2935 blockhashes contract.
    pub(crate) fn apply_blockhashes_contract_call(
        &mut self,
        parent_block_hash: B256,
        evm: &mut impl Evm<DB: DatabaseCommit>,
    ) -> Result<(), BlockExecutionError> {
        if let Some(result) =
            transact_blockhashes_contract_call(&self.spec, parent_block_hash, evm)?
        {
            evm.db_mut().commit(result.state);
        }
        Ok(())
    }
}

/// Runs the EIP-2935 pre-block call when Feynman is active and the block is not genesis.
#[inline]
fn transact_blockhashes_contract_call<Halt>(
    spec: impl DogeosHardforks,
    parent_block_hash: B256,
    evm: &mut impl Evm<HaltReason = Halt>,
) -> Result<Option<ResultAndState<Halt>>, BlockExecutionError> {
    if !spec.is_feynman_active_at_timestamp(evm.block().timestamp().to()) {
        return Ok(None);
    }
    if evm.block().number().to::<u64>() == 0 {
        return Ok(None);
    }

    evm.transact_system_call(
        alloy_eips::eip4788::SYSTEM_ADDRESS,
        HISTORY_STORAGE_ADDRESS,
        parent_block_hash.0.into(),
    )
    .map(Some)
    .map_err(|error| {
        BlockValidationError::BlockHashContractCall {
            message: error.to_string(),
        }
        .into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ScrollDefaultPrecompilesFactory, ScrollEvmFactory};
    use alloc::boxed::Box;
    use alloy_eips::eip2935::HISTORY_STORAGE_CODE;
    use alloy_evm::{EvmEnv, EvmFactory};
    use alloy_primitives::{U256, keccak256};
    use dogeos_hardforks::{DogeosChainHardforks, DogeosHardfork, ForkCondition};
    use revm::{
        Database,
        bytecode::Bytecode,
        context::{BlockEnv, CfgEnv},
        database::{EmptyDB, State},
        state::AccountInfo,
        state::EvmState,
    };
    use revm_scroll::ScrollSpecId;
    use std::sync::{Arc, Mutex};

    fn state_with_history_contract() -> State<EmptyDB> {
        let mut state = State::builder()
            .with_database(EmptyDB::default())
            .with_bundle_update()
            .build();
        state.insert_account(
            HISTORY_STORAGE_ADDRESS,
            AccountInfo {
                code_hash: keccak256(HISTORY_STORAGE_CODE.as_ref()),
                code: Some(Bytecode::new_raw(HISTORY_STORAGE_CODE.clone())),
                ..Default::default()
            },
        );
        state
    }

    fn block_env(number: u64, timestamp: u64) -> BlockEnv {
        BlockEnv {
            number: U256::from(number),
            timestamp: U256::from(timestamp),
            ..Default::default()
        }
    }

    #[test]
    fn skips_blockhash_call_before_feynman() {
        let mut caller = ScrollSystemCaller::new(DogeosChainHardforks::new([(
            DogeosHardfork::Feynman,
            ForkCondition::Timestamp(100),
        )]));
        let mut evm = ScrollEvmFactory::<ScrollDefaultPrecompilesFactory>::default().create_evm(
            state_with_history_contract(),
            EvmEnv::new(
                CfgEnv::new_with_spec(ScrollSpecId::FEYNMAN),
                block_env(1, 99),
            ),
        );
        evm.db_mut().set_state_hook(Some(Box::new(|_: EvmState| {
            panic!("blockhash hook fired before Feynman")
        })));

        caller
            .apply_blockhashes_contract_call(B256::repeat_byte(0x11), &mut evm)
            .unwrap();

        assert_eq!(
            evm.db_mut()
                .storage(HISTORY_STORAGE_ADDRESS, U256::ZERO)
                .unwrap(),
            U256::ZERO
        );
    }

    #[test]
    fn stores_parent_hash_after_feynman() {
        let mut caller = ScrollSystemCaller::new(DogeosChainHardforks::new([(
            DogeosHardfork::Feynman,
            ForkCondition::Timestamp(0),
        )]));
        let parent_hash = B256::repeat_byte(0x22);
        let updates = Arc::new(Mutex::new(Vec::new()));
        let hook_updates = Arc::clone(&updates);
        let mut evm = ScrollEvmFactory::<ScrollDefaultPrecompilesFactory>::default().create_evm(
            state_with_history_contract(),
            EvmEnv::new(
                CfgEnv::new_with_spec(ScrollSpecId::FEYNMAN),
                block_env(1, 1),
            ),
        );

        evm.db_mut()
            .set_state_hook(Some(Box::new(move |state: EvmState| {
                let mut keys = state.keys().copied().collect::<Vec<_>>();
                keys.sort_unstable();
                hook_updates.lock().unwrap().push(keys);
            })));

        caller
            .apply_blockhashes_contract_call(parent_hash, &mut evm)
            .unwrap();

        assert_eq!(
            B256::from(
                evm.db_mut()
                    .storage(HISTORY_STORAGE_ADDRESS, U256::ZERO)
                    .unwrap()
            ),
            parent_hash
        );
        let updates = updates.lock().unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0], [HISTORY_STORAGE_ADDRESS]);
    }

    /// Runs the EIP-2935 pre-block calls of blocks 1 and 2 against the history account loaded
    /// from the mainnet genesis allocation rather than a test-injected copy, so a missing account
    /// or history code that does not store parent hashes by block number fails here. The exact
    /// code is pinned by `mainnet_genesis_contains_canonical_history_account` in
    /// `dogeos-chainspec`.
    #[test]
    fn mainnet_genesis_history_account_stores_parent_hashes() {
        use dogeos_chainspec::DOGEOS_MAINNET;

        let genesis_account = DOGEOS_MAINNET
            .genesis()
            .alloc
            .get(&HISTORY_STORAGE_ADDRESS)
            .expect("mainnet genesis allocates the EIP-2935 history account");
        let code = Bytecode::new_raw_checked(
            genesis_account
                .code
                .clone()
                .expect("the mainnet history account has code"),
        )
        .expect("valid genesis bytecode");
        let mut state = State::builder()
            .with_database(EmptyDB::default())
            .with_bundle_update()
            .build();
        state.insert_account_with_storage(
            HISTORY_STORAGE_ADDRESS,
            AccountInfo {
                balance: genesis_account.balance,
                nonce: genesis_account.nonce.unwrap_or_default(),
                code_hash: code.hash_slow(),
                code: Some(code),
                ..Default::default()
            },
            genesis_account
                .storage_slots()
                .map(|(slot, value)| (slot.into(), value))
                .collect(),
        );

        let mut caller = ScrollSystemCaller::new(DOGEOS_MAINNET.clone());
        let block_one_parent = DOGEOS_MAINNET.genesis_hash();
        let block_two_parent = B256::repeat_byte(0x55);
        for (number, parent_hash) in [(1, block_one_parent), (2, block_two_parent)] {
            let mut evm = ScrollEvmFactory::<ScrollDefaultPrecompilesFactory>::default()
                .create_evm(
                    state,
                    EvmEnv::new(
                        CfgEnv::new_with_spec(ScrollSpecId::TSUKI_V2),
                        block_env(number, DOGEOS_MAINNET.genesis_timestamp() + number),
                    ),
                );
            caller
                .apply_blockhashes_contract_call(parent_hash, &mut evm)
                .unwrap();
            state = evm.into_db();
        }

        // Block n stores its parent hash at slot (n - 1) % 8191.
        for (slot, parent_hash) in [(0, block_one_parent), (1, block_two_parent)] {
            assert_eq!(
                B256::from(
                    state
                        .storage(HISTORY_STORAGE_ADDRESS, U256::from(slot))
                        .unwrap()
                ),
                parent_hash
            );
        }
    }

    #[test]
    fn skips_blockhash_call_at_genesis() {
        let mut caller = ScrollSystemCaller::new(DogeosChainHardforks::mainnet());
        let mut evm = ScrollEvmFactory::<ScrollDefaultPrecompilesFactory>::default().create_evm(
            state_with_history_contract(),
            EvmEnv::new(
                CfgEnv::new_with_spec(ScrollSpecId::FEYNMAN),
                block_env(0, 1),
            ),
        );
        evm.db_mut().set_state_hook(Some(Box::new(|_: EvmState| {
            panic!("blockhash hook fired at genesis")
        })));

        caller
            .apply_blockhashes_contract_call(B256::repeat_byte(0x33), &mut evm)
            .unwrap();

        assert_eq!(
            evm.db_mut()
                .storage(HISTORY_STORAGE_ADDRESS, U256::ZERO)
                .unwrap(),
            U256::ZERO
        );
    }

    #[test]
    fn pre_block_state_skips_empty_transitions() {
        use crate::transitions::apply_feynman_hard_fork;

        let mut state = state_with_history_contract();
        let updates = Arc::new(Mutex::new(Vec::new()));
        let hook_updates = Arc::clone(&updates);
        state.set_state_hook(Some(Box::new(move |state: EvmState| {
            hook_updates
                .lock()
                .unwrap()
                .push(state.keys().copied().collect::<Vec<_>>());
        })));

        assert!(!apply_feynman_hard_fork(&mut state).unwrap().is_empty());
        assert!(apply_feynman_hard_fork(&mut state).unwrap().is_empty());

        let updates = updates.lock().unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(
            updates[0],
            [crate::system_contracts::L1_GAS_PRICE_ORACLE_ADDRESS]
        );
    }
}
