# Upstream patch allowlist

This document records the Phase-B baseline. For the current Kasei branch and
Hegotá patch queue, see [Kasei experiment](KASEI_EXPERIMENT.md).

Phase B uses official Reth **v2.11.0**
`b9abbcc1b982755baa9021e6874e2e58936ca65f` as the direct base of a ported
compatibility patch queue, without A1 ancestry. The node selects release tag
`tsuki-v0.14.4-reth-v2.11.0`, locked to `0d49e1a7227e1ec938ed67cbfbe3656061693c54`.
The tag adds only branch reference documentation to merged PR #26 revision
`a5c9d8806d2aba65b95154dcc3d512ec92bf1fe5`. Its `UPSTREAM_PATCHES.md` records original
sources, regressions and removal criteria. The DogeOS adapter is pinned at
`0af9c49f3ca5f9e591730e6aadc6b12368186692` in `DogeOS69/dogeos-evm2`.

| Retained group | Required behavior |
| --- | --- |
| Downloaded-header transformation | Run the asynchronous compatibility transform after raw peer heuristics and before validation/persistence. Cancel abandoned transforms and preserve serving and error behavior. |
| State-dependent import validation | Read the resolved parent's post-state before serial/parallel/staged execution; preserve batch-cache reads and rejecting-hook order. |
| Canonical rewind preparation and completion | Reconstruct the ancestor before tracking it. Complete disk removal before publishing VALID or starting payload work. Stop the engine on a wait or completion error. |
| Runtime certificates and compatible dependency fixes | Preserve reviewed trust packaging and compatible fixes; keep unresolved security findings visible. |

The old trie seek boundary patch is already included upstream in 2.11. RocksDB
synchronous writes remain checked in the actual selected provider source by
`scripts/audit-rocksdb-durability.sh`. Static source inspection is separate from
crash/restart qualification.

## Native DogeOS execution

The node uses guarded `dogeos-evm2`, native Reth `EvmEnv`, `BlockExecutorFactory`,
`CacheDB`, and `BundleState`. It removes runtime REVM/alloy-evm dependencies. A1's
REVM implementation is used only by an external differential oracle. evm2 and
reth-core source identities and root patches match upstream exactly; see
`DEPENDENCY_AUDIT.md` for the full immutable selections.

DogeOS retains Shanghai plus its established Scroll extensions, NativeDOGE,
L1 fees/messages, system calls, EIP-7702 behavior and nonce boundary. No additional
hardfork, BAL or slot-number protocol is activated. State hooks stream accepted
transaction/system/transition changes through the native executor. Payload
finalization releases hooks before awaiting state-root completion.

Execution witnesses explicitly select **Legacy** mode. Native read caches alone
are insufficient: accepted bundle writes must be applied before witness
collection so newly written code is retained. Message-queue account/slot reads
remain part of the node witness. The node-local RPC filter omits the implicit
empty-bytecode entry seeded by native `CacheDB`; it retains every nonempty code
entry, duplicates, deployments and all other witness data. Legacy mode remains
selected; no external Reth source or golden fixture was changed.

## Qualification

```sh
CARGO_TARGET_DIR=target-node CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=3 \
  rustup run 1.100.0 scripts/verify-workspace.sh
```

The source guard rejects local integration paths and all unreviewed git sources.
Frozen fixture hashes, Engine/RPC/fee/hash parity, all retained tests, canonical
rewind behavior and runtime differential replay remain independent gates. See
`DEPENDENCY_AUDIT.md` for the fork's accepted advisory risks and the unresolved
findings in the consumer graph.

Historical qualification on the old graph (pins in `DEPENDENCY_AUDIT.md`) at node
`5292db93026833c96a4506e4568ef155c99c9cf7` passed
**305 tests, 0 failed, 0 ignored**, with the full workspace verification script.
Main's generator exited 0 and all seven complete payload JSON values plus all
seven normalized witnesses matched A1
`d2682fcc699cdbe891d12ab81773358ef731775b`. Normalization only sorts state/code/key
arrays, preserving duplicates and header order. See
[the exact-commit record](PROVENANCE.md#phase-b-exact-commit-qualification) for
commands, wrong-fee/pending/simulation/proof/noncanonical-parent coverage and
local evidence paths. No local runtime artifact replaces a frozen fixture.

The historical adapter qualification retained A2's **269 exact / 9 known /
0 unexpected** result across 278 fixtures and its unchanged **12-field
allowance**. The node EVM suite passed 76
native tests. These are bounded qualification results; broader historical replay,
trace, crash/recovery and performance work remain open.

Historical node `319794a25` workspace CI succeeded in
[run 47790663630](https://github.com/DogeOS69/dogeos-reth/actions/runs/47790663630).
Hosted CI for the refreshed graph remains pending. The historical tests and
runtime evidence above predate the merged Reth pin. See `DEPENDENCY_AUDIT.md`
for the tested graph and historical Reth CI.
