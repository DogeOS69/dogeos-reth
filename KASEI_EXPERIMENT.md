# Kasei infrastructure experiment

This branch ports the existing DogeOS node onto the upstream Hegotá experimental
execution stack. It preserves the existing fork schedule through TsukiV2. Kasei
activation and its business-required PQ features remain separate implementation
work; upgrading these dependencies does not enable them.

## Checkouts and sources

These branches form the experiment; only this node checkout is needed to build:

| Directory | Branch | Baseline |
| --- | --- | --- |
| `reth` | `codex/kasei-hegota` | `paradigmxyz/reth` `hegota-devnet-0` at `5f26a52e15d2dd52d823fc44ad76138868de2cd0` |
| `dogeos-evm2` | `codex/kasei-experiment` | DogeOS adapter `0af9c49f3ca5f9e591730e6aadc6b12368186692` |
| `dogeos-reth` | `codex/kasei-experiment` | DogeOS node `59532f9005a68c184d772dcdbe16d6925f5cef76` |

Published dependency commits: Reth `1c35135572cb6799effb7b586b7c1320c9d70df6` and
adapter `0e4321f5feb5987b00d24a3f6f3c748556e38bf5`.

Reth starts directly on the upstream branch, with the DogeOS patch queue ported
on top. Its [patch inventory](https://github.com/DogeOS69/reth/blob/1c35135572cb6799effb7b586b7c1320c9d70df6/UPSTREAM_PATCHES.md)
records retained hooks, rewind ordering, cancellation, dependency fixes and absorbed
upstream patches.

The root Cargo patches match upstream's evm2, Alloy, EIPs and reth-core revisions.
`scripts/verify-dependency-graph.sh` verifies those exact remote sources, one evm2
runtime and no REVM. It rejects external local-path dependencies. The node also
pins Reth's vendored JSON-RPC library to the same commit.

All cross-repository Cargo dependencies use immutable Git revisions and the
lockfile records their resolved sources. No sibling checkouts or local branch
names are required. The earlier provenance and Phase-B reports in this repository
describe the pre-experiment baseline, not this branch's source graph.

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

After replacing sibling paths with published Git revisions, the 307 workspace
tests, source/fixture/durability checks and workspace formatting were rerun and
passed. Metadata confirms no external local paths and no package-version drift;
the provenance checker also rejects an injected external local dependency,
an incorrect Reth revision and a duplicate evm2 package.

The test run includes compact/JSON roundtrips, payload building, pool maintenance,
witness recording, execution fee paths and disabled frame requests.
Unused root Alloy patches, upstream CLI macro deprecations and the pre-existing
spike crate's unused-dependency notices remain warnings.

With Git dependencies, `cargo fmt --all -- --check` applies to this workspace.

The historical upgrade-consistency harness has not been rerun for this branch.
No live devnet, SBV/zkVM proving run or Kasei activation test is claimed here.
