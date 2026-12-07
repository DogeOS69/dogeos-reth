//! Native execution fixtures shared by the crate's regression tests.

use crate::ScrollEvmEnv;
use alloy_consensus::{TxLegacy, transaction::Recovered};
use alloy_primitives::{Address, U256};
use dogeos_evm2::{DogeOSBlockEnv, DogeOSSpecId, DogeOSTransaction, L1FeeInputs};
use evm2::{
    AccountInfo,
    block::{BlockState, BundleState},
    evm::{CacheDB, PendingState},
};

pub(crate) fn seed<DB>(
    db: &mut CacheDB<DB>,
    address: Address,
    info: AccountInfo,
    storage: impl IntoIterator<Item = (U256, U256)>,
) {
    db.insert_account_info(&address, info);
    for (key, value) in storage {
        db.insert_account_storage(&address, &key, &value);
    }
}

pub(crate) fn bundle(pending: &PendingState) -> BundleState {
    let mut state = BlockState::new();
    for account in pending.changes().account_changes() {
        state.commit_account_changes(account, None);
    }
    state.into_bundle()
}

pub(crate) fn env(spec: DogeOSSpecId) -> ScrollEvmEnv {
    ScrollEvmEnv::new(spec, DogeOSBlockEnv::default(), 1)
}

pub(crate) fn transaction(tx: TxLegacy, signer: Address) -> Recovered<DogeOSTransaction> {
    DogeOSTransaction::from_recovered(
        Recovered::new_unchecked(tx, signer),
        L1FeeInputs {
            rlp_bytes: Some(Default::default()),
            compression_ratio: Some(crate::TX_L1_FEE_PRECISION_U256),
            compressed_size: Some(0),
        },
    )
}
