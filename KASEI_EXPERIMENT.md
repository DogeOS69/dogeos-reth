# Kasei infrastructure experiment

This branch ports the existing DogeOS node onto the upstream Hegotá experimental
execution stack. It preserves the existing fork schedule through TsukiV2. Kasei
activation and its business-required PQ features remain separate implementation
work; upgrading these dependencies does not enable them.

## Checkouts and sources

Use these three sibling checkouts:

| Directory | Branch | Baseline |
| --- | --- | --- |
| `reth` | `codex/kasei-hegota` | `paradigmxyz/reth` `hegota-devnet-0` at `5f26a52e15d2dd52d823fc44ad76138868de2cd0` |
| `dogeos-evm2` | `codex/kasei-experiment` | DogeOS adapter `0af9c49f3ca5f9e591730e6aadc6b12368186692` |
| `dogeos-reth` | `codex/kasei-experiment` | DogeOS node `59532f9005a68c184d772dcdbe16d6925f5cef76` |

Validated local dependency commits: Reth `a7131c4bdddce8e54a633403a1c31c4fec3be349` and
adapter `cfb0eee363ddb9431089b6ee86817f6e87e5fd8f`.

Reth starts directly on the upstream branch, with the DogeOS patch queue ported
on top. Its [patch inventory](../reth/UPSTREAM_PATCHES.md) records retained hooks,
rewind ordering, cancellation, dependency fixes and absorbed upstream patches.

The root Cargo patches match upstream's evm2, Alloy, EIPs and reth-core revisions.
`scripts/verify-dependency-graph.sh` verifies those exact sources, one evm2 runtime,
no REVM, and the expected sibling checkouts. The node also uses Reth's vendored
JSON-RPC library, avoiding a second incompatible JSON-RPC type family.

This branch uses local relative Cargo paths. It is not a standalone release or
CI checkout. Publish the patch branches and replace the local paths with immutable
remote revisions before distribution. The earlier provenance and Phase-B reports
in this repository describe the pre-experiment baseline, not this branch's source
graph or verification results.

## Compatibility adaptations

- Implement the borrowed-inspector execution method through the guarded DogeOS
  adapter, including compression metadata and L1 fee charging.
- Preserve the existing compact transaction signature layout, including the L1
  message placeholder signature, under the new optional-signature trait.
- Adapt Engine payload conversion to shared sealed blocks and renamed validation
  errors. BAL and slot-number rejection remain. Upstream removed inclusion-list
  sidecar fields, so the obsolete accessor and its DTO-only test are removed.
- Adapt RPC receipt and effective-gas-price fields to Alloy's `U256` representation;
  existing JSON quantity fixtures remain authoritative.
- Reject explicit and inferred EIP-8141 requests in transaction building,
  preparation, calls and simulation until fork activation is implemented.
- Adapt pool conversion and JSON-RPC registration signatures.
- Keep pool maintenance tests on real providers, using the unique canonical-state
  writer; adapt witness test providers to the new proof API.
- Keep the RocksDB synchronous-write audit, targeting Reth 2.12.1.

Blob/KZG functionality remains disabled. No EIP-8288 activation is introduced.

## Validation

Rust 1.100.0, macOS:

- `cargo check --locked --workspace --all-targets`: passed.
- `cargo nextest run --locked --workspace --all-targets -j 3 --retries 0
  --no-fail-fast`: 307 passed, zero skipped.
- `cargo clippy --locked --workspace --all-targets -- -D warnings`: passed.
- `cargo check --locked --workspace --no-default-features`: passed.
- Source-provenance, frozen fixture and RocksDB durability source checks: passed.
- DogeOS package formatting and `git diff --check`: passed.

The test run includes compact/JSON roundtrips, payload building, pool maintenance,
witness recording, execution fee paths and disabled frame requests.
Unused root Alloy patches, upstream CLI macro deprecations and the pre-existing
spike crate's unused-dependency notices remain warnings.

For formatting in this local layout, select the DogeOS workspace packages with
`cargo fmt -p <package> ...`; `cargo fmt --all` also traverses the sibling Reth
workspace, whose formatter requires its own pinned nightly toolchain.

The historical upgrade-consistency harness has not been rerun for this branch.
No live devnet, SBV/zkVM proving run or Kasei activation test is claimed here.
