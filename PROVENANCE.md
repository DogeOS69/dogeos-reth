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

The A1 node baseline is `d2682fcc699cdbe891d12ab81773358ef731775b`, preserved as the external runtime oracle at
`/Users/hhq/.codex/worktrees/reth-v281/runtime-corpus-ci-d2682fcc` with the seven
original payloads in `node/payloads/1.json` through `7.json`. Existing historical
oracle/fixture provenance above remains applicable; A1 passes are not Phase B
passes, and no protocol/genesis fixture is rewritten for this migration.

Phase B uses pristine upstream v2.11.0 `b9abbcc1b982755baa9021e6874e2e58936ca65f`
as the patch queue base. The Reth dependency selects
`tag = "tsuki-v0.14.4-reth-v2.11.0"`, locked to `0d49e1a7227e1ec938ed67cbfbe3656061693c54`.
The tagged commit adds only `UPSTREAM_PATCHES.md` changes to merged PR #26
revision `a5c9d8806d2aba65b95154dcc3d512ec92bf1fe5`.
The graph retains evm2 `66687c18b34d3bdbb899f5eb7605070615c03475` through the
upstream DaniPopes redirect and reth-core `275ce4cf5befeb9f1e8acd935ff2882d2d25fc61`.
The adapter is pinned at
`0af9c49f3ca5f9e591730e6aadc6b12368186692` in
`https://github.com/DogeOS69/dogeos-evm2.git`, based on A2 PR1. The provenance gate
rejects temporary path overrides. See `DEPENDENCY_AUDIT.md` for real validation evidence
and remaining security blockers. Engine wire versions, hardfork configuration and
the DA encoder revision remain unchanged. Witness generation explicitly uses
Legacy mode, including accepted writes and message-queue witness reads.

## Phase B exact-commit qualification

The following is historical evidence on Reth `d0413bccbc0c08829ae42f4d9bc65d8ddddedb51` and
adapter `bf56f7fd0bcaf47846342e1b3c319c1e66cbd4e1`. These runtime tests
predate the merged Reth pin. See `DEPENDENCY_AUDIT.md` for the selected graph.

Main ran the runtime corpus on pushed node revision
`5292db93026833c96a4506e4568ef155c99c9cf7` against A1 baseline
`d2682fcc699cdbe891d12ab81773358ef731775b`. The final local workspace gate on
the same node revision passed **305 tests, 0 failed, 0 ignored**, including
formatting, source/fixture/durability checks, Clippy and no-default-features.
Its log is
`/Users/hhq/.codex/worktrees/reth-phase-b/dogeos-reth/target-node-witness-final-verify.log`.

The runtime generator exited **0**. The comparison report records exact equality
for all seven full payload JSON values and all seven normalized witnesses.
Witness normalization only sorts the `state`, `codes` and `keys` arrays,
preserving duplicates. Header ordering and every other field remain unchanged;
the comparator removes no entries or fields. The node's Legacy RPC compatibility
filter omits the implicit empty-code cache entry while retaining all nonempty
code, including duplicates and newly deployed bytecode.

The run exercised ordinary transfers, a busy block, an L1 message, a system-config
overhead update and subsequent fees, wrong-fee `INVALID` rejection, pending-block
and `eth_simulateV1` behavior, system-config proof coverage in all seven witnesses,
and replay against noncanonical parents. This is seven-block runtime evidence;
broader historical-chain replay, trace, failure-recovery and performance
qualification remain pending.

| Local evidence | Path |
| --- | --- |
| Comparison report | `/Users/hhq/.codex/worktrees/reth-phase-b/runtime-5292db930-comparison.json` |
| Generator log | `/Users/hhq/.codex/worktrees/reth-phase-b/runtime-5292db930.log` |
| Candidate corpus and provenance | `/Users/hhq/.codex/worktrees/reth-phase-b/runtime-corpus-5292db930` |
| A1 baseline corpus | `/Users/hhq/.codex/worktrees/reth-v281/runtime-corpus-ci-d2682fcc` |

Payloads are in each corpus's `node/payloads/1.json` through `7.json`; witnesses
are the corpus-root `1.json` through `7.json`. Candidate `provenance.json` records
the exact tested revision. These local files are qualification evidence; no
golden fixture, genesis or `fixtures/SHA256SUMS` entry changed.

Reproduction commands from the node checkout at the tested revision (the new
output directory keeps the recorded corpus intact):

```sh
CARGO_TARGET_DIR=target-node CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=3 \
  rustup run 1.100.0 scripts/verify-workspace.sh
CARGO_TARGET_DIR=target-node CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=3 \
  rustup run 1.100.0 scripts/tsuki-witness-corpus/generate.sh \
  /Users/hhq/.codex/worktrees/reth-phase-b/runtime-corpus-5292db930-recheck
```

The following read-only command reproduces the comparison rule on the recorded
corpora:

```sh
python3 - <<'PYCOMPARE'
import json
from pathlib import Path

baseline = Path('/Users/hhq/.codex/worktrees/reth-v281/runtime-corpus-ci-d2682fcc')
candidate = Path('/Users/hhq/.codex/worktrees/reth-phase-b/runtime-corpus-5292db930')

def read(path):
    return json.loads(path.read_text())

def normalize(witness):
    return {**witness, **{key: sorted(witness[key]) for key in ('state', 'codes', 'keys')}}

for block in range(1, 8):
    name = f'{block}.json'
    assert read(baseline / 'node' / 'payloads' / name) == read(candidate / 'node' / 'payloads' / name)
    assert normalize(read(baseline / name)) == normalize(read(candidate / name))
print('7 exact payloads; 7 exact normalized witnesses')
PYCOMPARE
```

The historical adapter pinned at `bf56f7fd0bcaf47846342e1b3c319c1e66cbd4e1` inherits A2's
278-fixture qualification against execution-specs revision
`f368c0abf9953f53ac44a29da8406de40271a8fa`: **269 exact matches, 9 known
differences, 0 unexpected differences**. The checker still requires the same
**12 field differences** across those synthetic balance-overflow cases; the
allowance was not widened. The pinned adapter's `README.md` execution-fixture
commands and `docs/migration.md` describe that separate, bounded qualification.
Neither that result nor this node corpus claims universal protocol equality.

Historical node `319794a25` workspace CI completed with **SUCCESS** in
[run 47790663630](https://github.com/DogeOS69/dogeos-reth/actions/runs/47790663630)
on the old graph. New-head CI is pending. Historical adapter `bf56` CI was green;
former Reth `37ceb59` passed compact-codec and remaining build/test checks while
cargo-deny and its aggregates failed under the policy in effect at that revision.
The consumer's unresolved findings, including the separate DA zstd 0.13.3 advisory,
are listed in
[the current dependency audit](DEPENDENCY_AUDIT.md#remaining-security-qualification-blockers).
