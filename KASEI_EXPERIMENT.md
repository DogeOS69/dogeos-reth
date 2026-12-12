# Kasei infrastructure experiment

This branch ports the existing DogeOS node onto the upstream Hegotá experimental
execution stack. It preserves the existing fork schedule through TsukiV2. Kasei
now has an optional `kaseiTime` activation boundary and a distinct adapter spec ID.
Built-in networks leave it unscheduled; its business-required PQ features remain
separate implementation work. The marker currently inherits TsukiV2 rules.

## Checkouts and sources

These branches form the experiment; only this node checkout is needed to build:

| Directory | Branch | Baseline |
| --- | --- | --- |
| `reth` | `codex/kasei-hegota` | `paradigmxyz/reth` `hegota-devnet-0` at `5f26a52e15d2dd52d823fc44ad76138868de2cd0` |
| `dogeos-evm2` | `codex/kasei-experiment` | DogeOS adapter `0af9c49f3ca5f9e591730e6aadc6b12368186692` |
| `dogeos-reth` | `codex/kasei-experiment` | DogeOS node `59532f9005a68c184d772dcdbe16d6925f5cef76` |

Published dependency commits: Reth `1c35135572cb6799effb7b586b7c1320c9d70df6` and
adapter `a3780f1c4f16006d49695a84004b8c3289592854`.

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

## Kasei fork boundary

`DogeosHardfork::Kasei` follows TsukiV2. Custom genesis documents can set
`config.kaseiTime` (number, decimal string or hexadecimal string), requiring
`tsukiV2Time` at or before it. An absent or null value leaves Kasei disabled;
mainnet, Chikyu and dev keep `Never` by default. At activation, block import,
Engine payload conversion and payload building select `DogeOSSpecId::KASEI`.
The timestamp participates in the existing P2P fork-ID schedule without changing
the genesis block hash. The adapter retains its TsukiV2 default and execution
baseline; adding this marker does not activate the Kasei EIPs.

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

- Workspace nextest coverage: 274 non-chainspec tests passed. After adapting the
  upstream latest-fork oracle for an unscheduled final fork, all 39 chainspec tests
  passed in the targeted rerun (313 distinct tests covered overall).
- `cargo clippy --locked --workspace --all-targets -- -D warnings`: passed.
- `cargo check --locked --workspace --no-default-features`: passed.
- Source-provenance, frozen fixture and workspace formatting checks: passed.
- Adapter: three spec tests, 10 integration tests and one doctest passed;
  all-feature Clippy and no-default-features checks passed.

Coverage includes Kasei timestamp validation, before/at/after activation, custom
config roundtrips, built-in defaults, unchanged frozen fork IDs and genesis hashes,
import/build/Engine selection, plus existing execution and witness regressions.
The upstream `ChainSpec::latest_fork_id` assumes the final configured fork is active
at some point; the reference test now uses its normal fork-ID API at a maximum
head to handle the explicit `Never` entry. DogeOS already handles `Never` correctly.

Published dependency metadata has no external local paths. Unused root Alloy
patches, upstream CLI macro deprecations and the pre-existing spike crate's
unused-dependency notices remain warnings. The previous migration also passed
all-target compilation and the RocksDB synchronous-write source audit.

The historical upgrade-consistency harness has not been rerun for this branch.
No live devnet, SBV/zkVM proving run or Kasei EIP activation test is claimed here.
