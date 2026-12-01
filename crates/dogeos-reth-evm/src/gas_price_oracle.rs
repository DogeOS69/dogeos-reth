//! L1 Gas Price Oracle constants.
//!
//! Kept for existing callers; the constants and their layout source live in
//! [`crate::system_contracts`].

pub use crate::system_contracts::{
    GPO_BLOB_SCALAR_SLOT, GPO_COMMIT_SCALAR_SLOT, GPO_IS_CURIE_SLOT, GPO_IS_FEYNMAN_SLOT,
    GPO_IS_GALILEO_SLOT, GPO_L1_BASE_FEE_SLOT, GPO_L1_BLOB_BASE_FEE_SLOT, GPO_OVERHEAD_SLOT,
    GPO_OWNER_SLOT, GPO_PENALTY_FACTOR_SLOT, GPO_PENALTY_THRESHOLD_SLOT, GPO_SCALAR_SLOT,
    GPO_WHITELIST_SLOT, L1_GAS_PRICE_ORACLE_ADDRESS,
};
