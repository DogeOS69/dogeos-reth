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
| Reth | DogeOS `reth-v2.8.1` after PR #25 / `a4fa1c2dc4a97264af1078b6f412f27db07cb53c` |
| REVM | `43.0.3` |
| `revm-scroll` | REVM 43 execution adapter / `77a60901f189bce47d9dcc69df7d471293acdabf` |
| Alloy API family | `2.5.0` |
| alloy-evm | `0.39.0` |
| Alloy primitives / Solidity types / ABI parser | `1.6.1` |
| Reth registry compatibility crates | `0.8.2` |
| alloy-trie | `0.9.8` (Reth v2.8.1 lockfile selection) |
| discv5 | `7663c00ee0837ea98547caaedede95d9d6736f4d` (upstream v2.8.1 dependency) |
| da-codec | `54929786434f00efd00431517a332f1ec8ca58d4` (unchanged) |

The canonical DogeOS branch includes the patch queue based on pristine upstream
v2.8.1 (`d763342fa185e4e90ee79dc65f6a5706168b0bcb`). Compared with the
previous production pin `60a17131bc22aa78b0dccd654b96436834a4fe3c`, the
merged pin includes scoped lint corrections, rewind persistence error handling
and header-transform cancellation. The consumer lockfile changes only Reth git
source identities. Earlier build and runtime qualification predates this pin.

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

## Compatible CI updates and remaining security blockers

The selected Reth source includes five retained compatibility patch groups plus
follow-up dependency updates, behavior-preserving lint corrections and CI workflow
gating. This consumer retains the previously selected versions below.

| Package | Consumer lockfile selection |
| --- | --- |
| libz-sys | `1.1.33` |
| tokio | `1.53.3` (also the direct workspace dependency floor) |
| url / form_urlencoded | `2.5.9` / `1.2.3` |
| zstd-safe / zstd-sys | `7.4.0` / `2.1.2+zstd.1.5.7` |
| zstd | `0.13.3`, retained because the unchanged DA codec requires `=0.13.3` |

Reth keeps its manifest range at `zstd = "0.13"` to permit the DA codec's exact
pin, while its own lockfile selects zstd 0.13.4 (and 0.14.3 in the separate
version family). A dependency's lockfile does not control this workspace.
No zstd 0.14 / zstd-safe 8 branch is present in this consumer lockfile.

Reth PR #25's own `deny.toml` accepts five unresolved findings involving
`crypto-bigint` 0.5.5, `curve25519-dalek` 4.1.3, `chrono`, `humantime` and
`pin-utils`. Its `UPSTREAM_PATCHES.md` records the advisory IDs and removal
criteria. Reth also updates its own `serde_json` lock to 1.0.157 for
`RUSTSEC-2026-0649` and `RUSTSEC-2026-0650`. The node retains `serde_json`
1.0.151 and its existing advisory policy. The upstream lock and exceptions
apply to Reth's workspace.

The node also retains
[RUSTSEC-2026-0391](https://rustsec.org/advisories/RUSTSEC-2026-0391): zstd 0.13.3's
borrowed-context streaming constructors can carry abandoned plaintext into the
next stream. Updating zstd-safe/sys does not apply the high-level wrapper fix in
zstd 0.13.4. The DA helper creates a fresh encoder, but that observation does not
remove the package advisory or establish whole-graph non-reachability.

The findings in the consumer graph remain unresolved. Security qualification
requires separate advisory validation alongside the workspace checks below.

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
