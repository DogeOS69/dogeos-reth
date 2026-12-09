//! Idempotent Feynman+ protocol state transitions.

mod feynman;
mod galileo_v2;
mod tsuki;
mod tsuki_v2;

pub(crate) use feynman::apply_feynman_hard_fork;
pub(crate) use galileo_v2::apply_galileo_v2_hard_fork;
pub(crate) use tsuki::apply_tsuki_hard_fork;
pub(crate) use tsuki_v2::apply_tsuki_v2_hard_fork;

use alloy_primitives::{Address, U256};
use evm2::{
    AccountInfo, DatabaseError,
    evm::{CacheDB, DynDatabase, PendingState},
};

/// Accepts a protocol update while preserving transaction-boundary originals for block reverts.
fn commit_account_update<DB: DynDatabase>(
    db: &mut CacheDB<DB>,
    address: Address,
    original_info: Option<AccountInfo>,
    new_info: AccountInfo,
    storage: impl IntoIterator<Item = (U256, U256)>,
) -> Result<PendingState, DatabaseError> {
    let mut state = PendingState::default();
    state.insert_account(address, original_info, Some(new_info));
    for (slot, current) in storage {
        let original = db.get_storage(&address, &slot)?;
        state.insert_storage(address, slot, original, current);
    }
    db.commit_pending(&state);
    Ok(state)
}
