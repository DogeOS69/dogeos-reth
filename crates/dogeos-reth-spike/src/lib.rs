//! Dependency-resolution spike for the standalone DogeOS Reth migration.
//!
//! This crate deliberately contains no copied upstream Reth code and does not
//! claim to be a runnable node.  It is the first gate: Cargo must resolve one
//! Reth 2.11 / native evm2 / Alloy 2.5 family together with the DogeOS-owned EVM
//! dependency before component integration starts.

/// The upstream Reth release revision selected by the dependency audit.
pub const RETH_V2_REVISION: &str = "b9abbcc1b982755baa9021e6874e2e58936ca65f";

/// The pinned native evm2 release selected by the dependency audit.
pub const EVM2_REVISION: &str = "66687c18b34d3bdbb899f5eb7605070615c03475";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revisions_are_immutable_git_object_ids() {
        assert_eq!(RETH_V2_REVISION.len(), 40);
        assert_eq!(EVM2_REVISION.len(), 40);
        assert!(
            RETH_V2_REVISION
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        );
        assert!(EVM2_REVISION.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }
}
