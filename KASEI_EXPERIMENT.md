# Kasei infrastructure experiment

This branch ports the existing DogeOS node onto the upstream Hegotá experimental
execution stack. It preserves the existing fork schedule through TsukiV2. Kasei
now has an optional `kaseiTime` activation boundary and a distinct adapter spec ID.
Built-in networks leave it unscheduled. At Kasei, the adapter adds the minimum
PQ group: EIP-8141, EIP-7851 and EIP-8151. Other TsukiV2 rules remain in place.

## Checkouts and sources

These branches form the experiment; only this node checkout is needed to build:

| Directory | Branch | Baseline |
| --- | --- | --- |
| `reth` | `codex/kasei-hegota` | `paradigmxyz/reth` `hegota-devnet-0` at `f1b4763e9dc726493656b4f894fe68d83af9fab0` |
| `dogeos-evm2` | `codex/kasei-experiment` | DogeOS adapter `0af9c49f3ca5f9e591730e6aadc6b12368186692` |
| `dogeos-reth` | `codex/kasei-experiment` | DogeOS node `59532f9005a68c184d772dcdbe16d6925f5cef76` |

Pinned dependency commits: Reth `efee909af652393079ab152749d8e87ea2e03ba8` and
adapter `6279b56ec30829bd39f05fb76db85bcd456205a2`.

Reth starts directly on the upstream branch, with the DogeOS patch queue ported
on top. Its [patch inventory](https://github.com/DogeOS69/reth/blob/efee909af652393079ab152749d8e87ea2e03ba8/UPSTREAM_PATCHES.md)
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
baseline before activation. Kasei enables only the three PQ EIPs listed above.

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
- Support unsigned EIP-8141 envelopes in transaction/network/storage codecs, RPC
  requests and receipts, pool admission and block execution. Calls and execution
  reject them before Kasei; request construction itself is fork-independent.
- Adapt pool conversion and JSON-RPC registration signatures.
- Keep pool maintenance tests on real providers, using the unique canonical-state
  writer; adapt witness test providers to the new proof API.
- Keep the RocksDB synchronous-write audit, targeting Reth 2.12.1.

Blob/KZG functionality remains disabled. No EIP-8288 activation is introduced.

## PQ execution and DA payment

EIP-8141 uses native frame authorization and direct leanSPHINCS proof verification.
EIP-7851 supports self-delegation and retirement of outer ECDSA transactions and
EIP-7702 reauthorization; EIP-8151 applies the upstream ECRECOVER code-class rule.
Blobs, KZG, BLS12-381 and EIP-8288 remain disabled. No other Hegotá or Glamsterdam
features are enabled by selecting Kasei.

The approved **payer** pays execution and DA fees, including when it differs from
the sender. DA is reserved inside the signed `max_fee` budget, reducing the budget
available for execution and tips. Insufficient budgets reject the transaction;
the sender is not charged a second DA surcharge. DogeOS credits execution base
fees, tips and DA fees to the beneficiary. The interpreter fee hook is pinned at
`DogeOS69/evm2` `497312acb219a5c48f96d8bad8c0592e145eae11`.

Public pool admission executes the authorization prefix against canonical state
and records the approved payer and fee reservation. It revalidates on new heads:
the upstream dependency cache does not track DogeOS DA-oracle reads. Existing
witness policy also counts EIP-8151 code reads and conservatively reserves new
self-delegation markers. Full execution is checked again during payload building.

Frame receipts preserve upstream consensus encoding, payer and per-frame results.
DA fee is metadata in local storage and RPC, not a new consensus receipt field.
Historical transaction/receipt compact encodings remain unchanged.

## Validation

Pre-refresh validation on Rust 1.100.0/macOS (current refresh results are recorded in PR #73):

- Node workspace nextest: 320 passed, none skipped.
- Node workspace Clippy (`--all-targets -- -D warnings`) and no-default-features
  compilation passed. Existing upstream/manifest warnings remain.
- Three bincode tests passed, including preservation of the historical L1-message
  discriminant and roundtrip of the new frame payload.
- Source provenance, frozen fixture corpus, formatting and RocksDB durability
  source checks passed.
- Adapter: 3 unit, 14 integration tests and 1 doctest passed. The four Kasei
  integration tests include distinct sender/payer settlement, DA-budget rejection,
  real leanSPHINCS signatures and corrupted signatures, blob rejection and ECDSA
  retirement. All-feature Clippy and no-default-features checks also passed for
  the implementation.
- The upstream interpreter extension passed all 42 frame-transaction tests.

Node coverage includes canonical transaction/receipt codecs, RPC conversion,
public-pool admission, block fee settlement and receipts, witness policy and
activation boundaries. Built-in networks remain unscheduled.

The historical upgrade-consistency harness has not been rerun for this branch.
No live devnet or SBV/zkVM proving run is claimed.
