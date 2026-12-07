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

## Historical A1 evidence: Reth v2.8.1 migration inputs

This section records the earlier A1 migration. Current selected pins and source
provenance are recorded in [Phase B native evm2 migration](#phase-b-native-evm2-migration).
The current `Cargo.lock` and dependency guard authenticate that Phase B graph.

The A1 migration started from repository baseline
`304bef877139b24ce9713c84c67949913e090be0`. Its execution dependency family was
Reth v2.8.1 / REVM 43.0.3 / alloy-evm 0.39.0 / Alloy API 2.5.0 /
primitives 1.6.1 / Reth registry crates 0.8.2. Its lockfile constraints and
qualification gates were recorded in the A1 version of `DEPENDENCY_AUDIT.md`.

The A1 Reth compatibility stack was pinned at immutable remote revision
`60a17131bc22aa78b0dccd654b96436834a4fe3c`; its DogeOS execution adapter was pinned
at `77a60901f189bce47d9dcc69df7d471293acdabf`. The A1 `Cargo.lock` and then-current
`scripts/verify-dependency-graph.sh` authenticated those exact sources. That
migration preserved the frozen oracle, genesis and fixture inputs above.

The selected A1 revision included five retained compatibility patch groups plus
follow-up dependency security updates, source lint corrections and CI workflow
gating. Its lockfile did not determine this consumer's resolution. The unchanged
DA codec required zstd 0.13.3; the A1 node retained that version with updated
zstd-safe/sys, leaving `RUSTSEC-2026-0391` unresolved. A1 deferred broader
remediation and recorded five remaining Reth dependency blockers plus the separate
node advisory. Those findings described A1; current remaining findings are listed
in [the Phase B dependency audit](DEPENDENCY_AUDIT.md#remaining-security-qualification-blockers).
A1 included no DA/protocol change or security exception.

The Phase 0 spike used Reth v2.0.0
`eb4c15e5e36d8776d46629beae4c0a69af7ab04f` and evaluated DogeOS REVM
`1b87ecf17af029ac2f39e8ad362f3503ff2f4583`; those earlier revisions were not part
of the selected A1 v2.8.1 production graph.

## Phase B native evm2 migration

The A1 node baseline is `d2682fcc6`, preserved as the external runtime oracle at
`/Users/hhq/.codex/worktrees/reth-v281/runtime-corpus-ci-d2682fcc` with the seven
original payloads in `node/payloads/1.json` through `7.json`. Existing historical
oracle/fixture provenance above remains applicable; A1 passes are not Phase B
passes, and no protocol/genesis fixture is rewritten for this migration.

Phase B selects Reth v2.11.0 `b9abbcc1b982755baa9021e6874e2e58936ca65f`, evm2
`66687c18b34d3bdbb899f5eb7605070615c03475` through the upstream DaniPopes redirect,
and reth-core `275ce4cf5befeb9f1e8acd935ff2882d2d25fc61`. The DogeOS Reth fork is pinned at
`d0413bccbc0c08829ae42f4d9bc65d8ddddedb51`. The adapter is pinned at
`bf56f7fd0bcaf47846342e1b3c319c1e66cbd4e1` in
`https://github.com/DogeOS69/dogeos-evm2.git`, based on A2 PR1. The provenance gate
rejects temporary path overrides. See `DEPENDENCY_AUDIT.md` for real validation evidence
and remaining security blockers. Engine wire versions, hardfork configuration and
the DA encoder revision remain unchanged. Witness generation explicitly uses
Legacy mode, including accepted writes and message-queue witness reads.
