# Upstream patch allowlist

The execution baseline is official Reth **v2.8.1**
`d763342fa185e4e90ee79dc65f6a5706168b0bcb`. The reviewed DogeOS fork is pinned at
`60a17131bc22aa78b0dccd654b96436834a4fe3c`. Its `UPSTREAM_PATCHES.md` records the
source commits, regression tests and upstream-equivalence audit. Production Reth
crates must come from this immutable source; the legacy `scroll-reth` fork is not
permitted as a production dependency.

The retained compatibility patches fall into the following five groups. The
selected revision also includes the CI follow-up described below:

| Group | Reason and coverage | Removal condition |
| --- | --- | --- |
| Downloaded-header transformation | Optional async `HeaderTransform`, after raw peer-response heuristics and before validation/persistence; never changes served headers. Tests cover default delivery, order/identity, and error bypass. | The controlled historical-header compatibility window ends or upstream provides an equivalent hook. |
| State-dependent preimport validation | `ConfigureEvm` / `Executor` hooks read the resolved parent's post-state before execution. Engine serial/BAL and staged sync forward the same validation. Rejecting-hook tests verify context, parent state and ordering. | Upstream supplies equivalent state-dependent import validation. |
| Canonical rewind preparation and disk completion | Prepare/load the canonical ancestor before changing the tracked head; wait for disk removal before publishing VALID or building a payload. Four error/completion ordering regressions are retained. | Upstream provides equivalent preparation and completion ordering. |
| Trie seek boundary, upstream #28264 | Restrict seek skipping to exact-prefix equality so incremental account/storage roots cannot omit intervening leaves. Includes the upstream account/storage regression. | The selected upstream release includes #28264. |
| Certificate trust update | Preserve the reviewed TLS package fixes and runtime CA package floor. Consumer lockfile versions are checked separately because the dependency's lockfile does not control this workspace. | The selected upstream release has equivalent trust packages and image guard. |

RocksDB synchronous writes, the old P2P/RPC fixes, and the EIP-3607 empty-code
sender fix are already part of v2.8.1. They are not retained backports. The
workspace still checks synchronous writes in the actual selected provider source
with `scripts/audit-rocksdb-durability.sh`; crash/restart qualification remains
separate from that static check.

Upstream v2.8.1's `discv5` dependency is allowed only at
`7663c00ee0837ea98547caaedede95d9d6736f4d`. The existing DA codec remains pinned
at `54929786434f00efd00431517a332f1ec8ca58d4`. No other git source is admitted.

## CI follow-up beyond the retained groups

The selected revision also carries compatible dependency security updates,
behavior-preserving source and documentation lint corrections, and Cyclops
workflow gating. These are additional changes beyond the five retained patch
groups. Lint enforcement stays enabled. A skipped external audit job supplies no
passing security evidence.

This consumer applies the six targeted package updates listed in
`DEPENDENCY_AUDIT.md` while preserving the REVM/Alloy family and existing lockfile
edges. The unchanged DA codec requires exact zstd 0.13.3. Reth therefore keeps its
manifest range at `0.13`, with zstd 0.13.4 in its own lockfile; that lockfile does
not control this consumer. The node's zstd 0.13.3 remains affected by
`RUSTSEC-2026-0391` despite updated zstd-safe/sys.

This migration retains the current dependency stack; broader remediation is
deferred. The five remaining Reth dependency blockers and the node advisory are
detailed in `DEPENDENCY_AUDIT.md`. This batch makes no DA/protocol changes, adds
no security exception and does not claim a passing security gate.

## DogeOS execution adapter

`revm-scroll` is pinned at
`77a60901f189bce47d9dcc69df7d471293acdabf` in `DogeOS69/dogeos-revm`. It adapts
the existing execution behavior to REVM **43.0.3** / alloy-evm **0.39.0**, retaining
the Shanghai base with the established Scroll extensions, NativeDOGE precompile,
L1 fees, system transactions, EIP-7702 behavior, and the REVM 36 nonce boundary.
This is DogeOS-owned protocol behavior, outside the upstream-generic Reth queue.

No new protocol or `evm2` dependency is enabled. Alloy's newly representable BAL
hash and slot-number header fields remain rejected. The state hook now lives on
REVM `State`: transactions, system calls and protocol transitions each notify via
their database commit. Payload construction installs the hook before pre-execution
transitions and clears it before awaiting the state root.

## Reproduction

```sh
cargo +1.99.1 fetch --locked
rustup run 1.99.1 scripts/verify-workspace.sh
```

Exact source provenance, the dependency family, absence of `evm2`, frozen fixture
hashes, execution regressions, Clippy and explicit feature selection are separate
required gates. See `DEPENDENCY_AUDIT.md` for declared and resolved Rust floors.
