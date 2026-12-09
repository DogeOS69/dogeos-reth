# Oracle provenance

This repository starts as a standalone migration workspace. The legacy
`scroll-reth` fork is the behavior oracle until a replacement has passed the
qualification gates tracked in `TODO.md` and `CAPABILITY_MATRIX.md`.

## Pinned oracle

| Field | Value |
| --- | --- |
| Source repository | `https://github.com/DogeOS69/scroll-reth.git` |
| Source revision | `6b62297a0a8a3d88c873a0fb2a11b52d2cc8824f` |
| Source commit time | `2026-07-26T22:17:50-07:00` |
| Source subject | `fix(scroll): address revm migration review` |
| `Cargo.lock` SHA-256 | `853f76864b35545c47e71261607d3e20fc0d2534f45a6b34ca063c3a0dc713c5` |

The source fork was derived from `https://github.com/scroll-tech/reth.git`.
That is provenance only: no generic Reth crate from that fork may be copied
into this repository.

**Rename hazard:** the legacy fork previously lived at
`https://github.com/DogeOS69/dogeos-reth.git` — the URL that now denotes *this*
repository. Any downstream pin of that URL at a pre-rename revision refers to
the legacy fork, not to this workspace; audit such pins before trusting them.

## Frozen source inputs

The following files are the initial, byte-addressed source inputs for the
supported chain configurations.  `scripts/verify-oracle-baseline.sh` verifies
them against the pinned oracle checkout before an extraction changes them.

| Input | SHA-256 |
| --- | --- |
| `crates/scroll/chainspec/res/genesis/dogeos.json` | `87b23f048986196bdcffe74159b1bdf2924865196af6bda98cabcb4d2cd842da` |
| `crates/scroll/chainspec/res/genesis/chikyu_dogeos.json` | `c6effe795d7a5b000f07167ca1c97b6fa8c428acfdcf65641ee6bf9e4b32390b` |
| `crates/scroll/chainspec/res/genesis/dev.json` | `2e450321d7bf396ca9597d86e1cc5e603065e1ee78663f4b3b85d8265ba92619` |

These hashes address the *oracle-side* files. The repository-side Chikyu genesis
uses the network document supplied by Akase on 2026-10-20, including the actual
Galileo/Galileo V2/Tsuki timestamps and L1 configuration. Its header fields and
allocation match the previous repository document, so the computed genesis header
is unchanged. See `CHIKYU_HARDFORK_SCHEDULE.md` for the source and qualification scope.

The oracle checkout does not contain a fixture generator or a complete
differential replay corpus. This repository now freezes the initial byte-level
Engine V1 compatibility vectors under `fixtures/engine-v1/` and authenticates
them with `fixtures/SHA256SUMS`. The payload-ID vector is retained from the
legacy Scroll V1 compatibility implementation; the forced-L1-message vector is
from the local Engine qualification recorded in `ENGINE_V1_SMOKE.md`.
The old-to-new staged-sync comparison is frozen under `fixtures/sync/` and
documented in `SYNC_COMPATIBILITY_SMOKE.md`.

The staged-sync fixture records old-to-new dev oracle parity at block 300 for block, state,
transaction, and receipt roots plus selected RPC fields. It is not a substitute for a reproducible
oracle generator or Chikyu historical replay; broader transaction/receipt, reorg, RPC, and
execution-witness comparisons remain blocking qualification work.

## Verification

```sh
scripts/verify-oracle-baseline.sh /path/to/scroll-reth
scripts/verify-fixtures.sh
```

The baseline command intentionally validates source identity and chain inputs
only. The fixture command validates JSON structure and the byte manifest.
Neither command treats Storage V1 bytes as a protocol oracle.

## Reth v2.8.1 migration inputs

The migration baseline for this repository is
`304bef877139b24ce9713c84c67949913e090be0`. The execution dependency family is
Reth v2.8.1 / REVM 43.0.3 / alloy-evm 0.39.0 / Alloy API 2.5.0 /
primitives 1.6.1 / Reth registry crates 0.8.2. See `DEPENDENCY_AUDIT.md` for
lockfile constraints and the qualification gates.

The Reth dependency selects `tag = "tsuki-v0.14.4-reth-v2.8.1"`, locked to
`490ae46caecc12850ef0fc5e8c2737a2025ddbad`. The tagged commit adds only
`UPSTREAM_PATCHES.md` changes to merged PR #25 revision
`a4fa1c2dc4a97264af1078b6f412f27db07cb53c`. The execution adapter remains pinned at
`77a60901f189bce47d9dcc69df7d471293acdabf`. `Cargo.lock` and
`scripts/verify-dependency-graph.sh` authenticate the exact sources.

Historical binaries and build receipts keep their original Reth and wrapper
commits. The tag reference update was checked through locked Cargo metadata
and source verification.

The previous production pin was `60a17131bc22aa78b0dccd654b96436834a4fe3c`.
The merged revision adds rewind persistence error handling and cancellation
of abandoned header transforms. Prior execution results keep their original
source identities. The consumer lockfile changes only Reth source identities
and retains the independently pinned DA codec and zstd 0.13.3. See
`DEPENDENCY_AUDIT.md` for the fork's advisory policy and the findings in this
consumer graph.

The Phase 0 spike historically used Reth v2.0.0
`eb4c15e5e36d8776d46629beae4c0a69af7ab04f` and evaluated DogeOS REVM
`1b87ecf17af029ac2f39e8ad362f3503ff2f4583`; those historical revisions are not
the selected v2.8.1 production graph.
