//! Idempotent Feynman+ protocol state transitions.

mod feynman;
mod galileo_v2;
mod tsuki;
mod tsuki_v2;

pub(crate) use feynman::apply_feynman_hard_fork;
pub(crate) use galileo_v2::apply_galileo_v2_hard_fork;
pub(crate) use tsuki::apply_tsuki_hard_fork;
pub(crate) use tsuki_v2::apply_tsuki_v2_hard_fork;

use revm::{
    Database, DatabaseCommit,
    primitives::{Address, U256},
    state::{Account, AccountInfo, EvmState, EvmStorageSlot},
};

/// Commits a protocol-owned account update through REVM's public database boundary.
///
/// Reading every original slot before committing is important for witness generation and for
/// preserving the revert information accumulated by [`revm::database::State`].
///
/// Returns the committed state update. Database commit hooks observe the update directly.
///
/// `storage` must not yield the same slot twice. Each entry is inserted into the account's
/// storage map, so a repeated slot would silently keep only the last value yielded.
fn commit_account_update<DB>(
    db: &mut DB,
    address: Address,
    original_info: AccountInfo,
    new_info: AccountInfo,
    storage: impl IntoIterator<Item = (U256, U256)>,
) -> Result<EvmState, DB::Error>
where
    DB: Database + DatabaseCommit,
{
    let mut account = Account::from(original_info);
    account.info = new_info;
    account.mark_touch();

    for (slot, present_value) in storage {
        let original_value = db.storage(address, slot)?;
        account.storage.insert(
            slot,
            EvmStorageSlot::new_changed(
                original_value,
                present_value,
                revm::state::TransactionId::ZERO,
            ),
        );
    }

    let state = [(address, account)].into_iter().collect::<EvmState>();
    db.commit(state.clone());
    Ok(state)
}
