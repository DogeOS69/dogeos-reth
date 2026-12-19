# Kasei infrastructure experiment

This branch ports the existing DogeOS node onto the upstream Hegotá experimental
execution stack. It preserves the existing fork schedule through TsukiV2. Kasei
now has an optional `kaseiTime` activation boundary and a distinct adapter spec ID.
Built-in networks leave it unscheduled. At Kasei, the adapter adds the minimum
PQ group: EIP-8141, EIP-7851 and EIP-8151. Other TsukiV2 rules remain in place.

## Checkouts and sources

The node builds from a single checkout. The table lists the published commits
used by this branch. Branch names identify the PR stack for reviewers.

| DogeOS repository | Branch | Revision |
| --- | --- | --- |
| `dogeos-reth` | `codex/kasei-experiment` | PR base `e9dfa0dc919865451fef0ee1ac03b774f6613449` |
| `reth` | `codex/kasei-pq-fees` | `020f4a1b9748abe27be9eb25bb8ce5f08e206a36` |
| `dogeos-evm2` | `codex/kasei-pq` | `ef3fd8576678fe502e4a2fdab8f55f010addf16f` |
| `evm2` | `codex/kasei-pq` | `84f3fbb9c5d47f8abe13762fa2db8b33ee580103` |

The [Reth patch queue](https://github.com/DogeOS69/reth/blob/020f4a1b9748abe27be9eb25bb8ce5f08e206a36/UPSTREAM_PATCHES.md)
starts at `paradigmxyz/reth` `2c85cc6ebb1c7c01cc65b26febd9084fdcdb7cf8`.
The interpreter starts at `Rimeeeeee/evm2` `5bc1b1afb1faaccb49e57b32c960fb6999f58beb`.
The interpreter includes the proof scan fix from Rimeeeeee/evm2#12.
The PQ pin adds checked CREATE endowments and the frame payer fee hook.
The node pins Alloy, EIPs and reth-core from the same devnet and uses Reth's
vendored JSON-RPC library.
`scripts/verify-dependency-graph.sh` checks immutable remote revisions, a single
evm2 runtime and the absence of REVM and external local paths.

The node incorporates two changes from `master`. Direct imports check the body
against the signed header before caching it (#70, `4e66f687a12b842a2cbc615234aa6b66f302fd99`).
Network admission verifies the signer and the transaction root over borrowed
wire bytes before reserving queue space or decoding the full body
(#71, `c454d9677d99c1b0438be367cbd19408464ab1db`).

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

Blobs, KZG, BLS12-381, EIP-8288, BAL and EIP-8483 remain disabled.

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
`DogeOS69/evm2` `84f3fbb9c5d47f8abe13762fa2db8b33ee580103`.

Public pool admission executes the authorization prefix against canonical state
and records the approved payer and fee reservation. The pool ranks frames and
checks pending base fees using `floor((max_fee - DA) / reserved_gas)` as the
execution cap. Each new head triggers revalidation because upstream dependency
tracking misses the DogeOS DA oracle. Pricing reads the exact head that approved
the payer even if the fee cache lags behind. Existing witness policy also counts
EIP-8151 code reads and conservatively reserves new
self-delegation markers. Full execution is checked again during payload building.

Frame receipts preserve upstream consensus encoding, payer and per-frame results.
DA fee is metadata in local storage and RPC, not a new consensus receipt field.
Mined transaction `gasPrice` and receipt `effectiveGasPrice` use the same Kasei
gas reservation as the pool and report the interpreter's pre-refund GASPRICE.
Pending transactions retain the envelope estimate. Historical transaction and
receipt compact encodings remain unchanged.

## Validation

Use Rust 1.100.0 and run `cargo fetch --locked` followed by
`scripts/verify-workspace.sh`. The checks cover source provenance, frozen
fixtures, RocksDB durability, formatting, all workspace targets, Clippy and
the no-default-features build. The wire tests include a signed block with a
type `0x06` frame transaction and a modified body under the same signed header.

See PR #73 for results on this revision. These checks do not exercise the
upgrade-consistency harness, a live devnet or SBV/zkVM proving.
