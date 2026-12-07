# Dependency audit

The migration targets official Reth **v2.8.1** with the reviewed DogeOS patch
stack, REVM **43.0.3**, alloy-evm **0.39.0**, Alloy API **2.5.0**, Alloy
primitives/Solidity types **1.6.1**, and the Reth registry compatibility family
**0.8.2**. CI uses Rust **1.99.1**; the workspace and Reth declared minimum is **1.95**. The current lockfile
requires at least **1.96.0** through `vergen` / `vergen-git2` / `vergen-lib`
10.1.0. Rust 1.95 compatibility of this resolved graph is not claimed.

The migration preserves the existing DogeOS hardfork schedule, Shanghai-based
execution with the existing Scroll extensions, transaction and receipt encodings,
fees and consensus rules. No new protocol is enabled. The source audit explicitly
rejects `evm2` packages and features.

## Selected graph

| Component | Selection |
| --- | --- |
| Reth | v2.8.1 plus required DogeOS patches / `8ff5c08a251f1d65473c145c00c9a13c955f0af0` |
| REVM | `43.0.3` |
| `revm-scroll` | REVM 43 execution adapter / `77a60901f189bce47d9dcc69df7d471293acdabf` |
| Alloy API family | `2.5.0` |
| alloy-evm | `0.39.0` |
| Alloy primitives / Solidity types / ABI parser | `1.6.1` |
| Reth registry compatibility crates | `0.8.2` |
| alloy-trie | `0.9.8` (Reth v2.8.1 lockfile selection) |
| discv5 | `7663c00ee0837ea98547caaedede95d9d6736f4d` (upstream v2.8.1 dependency) |
| da-codec | `54929786434f00efd00431517a332f1ec8ca58d4` (unchanged) |

Both fork dependencies use immutable remote git revisions. The manifests,
lockfile and exact source allowlist must agree. Local/path overrides, unpublished
tags and unreviewed git sources remain rejected by the provenance gate.

The Reth v2.8.1 manifest permits alloy-trie patch releases, but `0.9.9` adds a
`HashBuilder` field that the selected Reth source does not initialize. The lockfile
therefore retains upstream's `0.9.8`. The independent `dogeos-protocol-types`
manifest uses Alloy `2.5` / primitives `1.6` compatibility ranges; it does not
inherit Reth workspace exact pins. Resolution in this workspace is checked for a
single matching version of each API component.

The upstream `discv5` git source is admitted at exactly the commit above; this is
an explicit addition to the source allowlist, not a git-source wildcard.

## Qualification

```sh
cargo +1.99.1 fetch --locked
rustup run 1.99.1 scripts/verify-workspace.sh
```

The workspace script checks formatting, exact source provenance, absence of
`evm2`, frozen fixtures, RocksDB synchronous writes, all-target compilation,
execution tests, Clippy with warnings denied, and explicit feature selection.
Provenance and fixture hashes are separate gates from execution regressions.
The `fixtures/SHA256SUMS` manifest remains byte-for-byte unchanged.
