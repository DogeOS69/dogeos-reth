use crate::system_contracts::{
    L2_MESSAGE_QUEUE_ADDRESS, NEXT_MESSAGE_INDEX_SLOT, WITHDRAW_TRIE_ROOT_SLOT,
};
use evm2::{
    DatabaseError,
    evm::{CacheDB, DynDatabase},
};

/// Loads protocol reads into the legacy execution witness cache.
pub trait LoadMessageQueueWitnessState {
    /// Loads the withdrawal queue account and root slot.
    fn load_withdraw_root(&mut self) -> Result<(), DatabaseError>;
    /// Loads the post-Tsuki next-message-index slot.
    fn load_next_message_index(&mut self) -> Result<(), DatabaseError>;
    /// Loads witness slots in execution order without changing state.
    fn load_message_queue_witness_state(
        &mut self,
        include_next_message_index: bool,
    ) -> Result<(), DatabaseError> {
        self.load_withdraw_root()?;
        if include_next_message_index {
            self.load_next_message_index()?;
        }
        Ok(())
    }
}

impl<DB: DynDatabase> LoadMessageQueueWitnessState for CacheDB<DB> {
    fn load_withdraw_root(&mut self) -> Result<(), DatabaseError> {
        self.get_account(&L2_MESSAGE_QUEUE_ADDRESS)?;
        self.get_storage(&L2_MESSAGE_QUEUE_ADDRESS, &WITHDRAW_TRIE_ROOT_SLOT)?;
        Ok(())
    }
    fn load_next_message_index(&mut self) -> Result<(), DatabaseError> {
        self.get_account(&L2_MESSAGE_QUEUE_ADDRESS)?;
        self.get_storage(&L2_MESSAGE_QUEUE_ADDRESS, &NEXT_MESSAGE_INDEX_SLOT)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_primitives::U256;
    use evm2::{AccountInfo, evm::InMemoryDB};

    #[test]
    fn loads_both_message_queue_slots_for_post_tsuki_witnesses() {
        let mut db = InMemoryDB::default();
        db.insert_account_info(&L2_MESSAGE_QUEUE_ADDRESS, AccountInfo::default());
        db.insert_account_storage(
            &L2_MESSAGE_QUEUE_ADDRESS,
            &WITHDRAW_TRIE_ROOT_SLOT,
            &U256::from(7),
        );
        db.insert_account_storage(
            &L2_MESSAGE_QUEUE_ADDRESS,
            &NEXT_MESSAGE_INDEX_SLOT,
            &U256::from(8),
        );
        let mut state = CacheDB::new(db);
        state.load_message_queue_witness_state(true).unwrap();
        let storage = &state.cache.storage[&L2_MESSAGE_QUEUE_ADDRESS].slots;
        assert_eq!(storage[&WITHDRAW_TRIE_ROOT_SLOT], U256::from(7));
        assert_eq!(storage[&NEXT_MESSAGE_INDEX_SLOT], U256::from(8));
        assert!(state.cache.accounts.contains_key(&L2_MESSAGE_QUEUE_ADDRESS));
    }

    #[test]
    fn pre_tsuki_witness_does_not_load_next_message_index() {
        let mut db = InMemoryDB::default();
        db.insert_account_info(&L2_MESSAGE_QUEUE_ADDRESS, AccountInfo::default());
        let mut state = CacheDB::new(db);
        state.load_message_queue_witness_state(false).unwrap();
        let storage = &state.cache.storage[&L2_MESSAGE_QUEUE_ADDRESS].slots;
        assert!(storage.contains_key(&WITHDRAW_TRIE_ROOT_SLOT));
        assert!(!storage.contains_key(&NEXT_MESSAGE_INDEX_SLOT));
    }
}
