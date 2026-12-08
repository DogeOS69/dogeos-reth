# Upstream patch allowlist

Phase B uses official Reth **v2.11.0**
`b9abbcc1b982755baa9021e6874e2e58936ca65f` as the direct base of a ported
compatibility patch queue, without A1 ancestry. PR #26 targets `reth-v2.11.0-base`.
The DogeOS fork is pinned at `c493a31fcfd415fdf72edcb7b09482d592aeae69` in
`https://github.com/DogeOS69/reth.git`. Its `UPSTREAM_PATCHES.md` records original
sources, regressions and removal criteria. The DogeOS adapter is pinned at
`0b8460dd5c5d28ed3a4259fe792784e9522bb40b` in `DogeOS69/dogeos-evm2`.

| Retained group | Required behavior |
| --- | --- |
| Downloaded-header transformation | Run the asynchronous compatibility transform after raw peer heuristics and before validation/persistence; preserve serving and error behavior. |
| State-dependent import validation | Read the resolved parent's post-state before serial/parallel/staged execution; preserve batch-cache reads and rejecting-hook order. |
| Canonical rewind preparation and completion | Reconstruct the ancestor before tracking it; complete disk removal before publishing VALID or starting payload work. |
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
rewind behavior and runtime differential replay remain independent gates. The
four remaining Reth dependency blockers and the DA zstd 0.13.3 advisory remain
unresolved security qualification blockers; no ignore or exception is added.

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

The adapter retains A2's **269 exact / 9 known / 0 unexpected** result across 278
fixtures and its unchanged **12-field allowance**. The node EVM suite passes 76
native tests. These are bounded qualification results; broader historical replay,
trace, crash/recovery and performance work remain open.

Historical node `319794a25` workspace CI succeeded in
[run 47790663630](https://github.com/DogeOS69/dogeos-reth/actions/runs/47790663630).
New-head CI remains pending. This update changes only source identities and
documentation; the historical tests/runtime evidence above was not rerun. See
`DEPENDENCY_AUDIT.md` for identical-tree qualification and historical Reth CI.
The existing security blockers remain recorded without new exceptions or ignores.
