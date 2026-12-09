//! Dependency-resolution spike for the standalone DogeOS Reth migration.
//!
//! This crate deliberately contains no copied upstream Reth code and does not
//! claim to be a runnable node.  It is the first gate: Cargo must resolve one
//! Reth 2.8.1 / REVM 43 / Alloy 2.5 family together with the DogeOS-owned EVM
//! dependency before component integration starts.

/// The pinned Reth production-stack revision selected by the dependency audit.
pub const RETH_V2_REVISION: &str = "490ae46caecc12850ef0fc5e8c2737a2025ddbad";

/// The pinned DogeOS REVM execution adapter selected by the dependency audit.
pub const DOGEOS_REVM_REVISION: &str = "77a60901f189bce47d9dcc69df7d471293acdabf";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revisions_are_immutable_git_object_ids() {
        assert_eq!(RETH_V2_REVISION.len(), 40);
        assert_eq!(DOGEOS_REVM_REVISION.len(), 40);
        assert!(
            RETH_V2_REVISION
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        );
        assert!(
            DOGEOS_REVM_REVISION
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        );
    }
}
