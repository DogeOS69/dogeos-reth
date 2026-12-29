# Kasei infrastructure experiment

This branch ports the existing DogeOS node onto the Hegotá devnet-1 experimental
execution stack. It preserves the existing fork schedule through TsukiV2. Kasei
now has an optional `kaseiTime` activation boundary and a distinct adapter spec ID.
Built-in networks leave it unscheduled; its business-required PQ features remain
separate implementation work. The marker currently inherits TsukiV2 rules.

## Checkouts and sources

The node builds from a single checkout. The table lists the published commits
used by this branch. Branch names identify the PR stack for reviewers.

| DogeOS repository | Branch | Revision |
| --- | --- | --- |
| `dogeos-reth` | `codex/phase-b-reth-evm2-v2.11.0` | PR base `59532f9005a68c184d772dcdbe16d6925f5cef76` |
| `reth` | `codex/kasei-hegota` | `5de3026630d8929f43e55b4cd55de41df7df740f` |
| `dogeos-evm2` | `codex/kasei-experiment` | `dc2d709dc78e0a20aad137a3dd1ec66ba7bdad37` |
| `evm2` | `codex/kasei-pq` | `c65df8444fc1beb91a0372d85ff0f8132ec004ac` |

The [Reth patch queue](https://github.com/DogeOS69/reth/blob/5de3026630d8929f43e55b4cd55de41df7df740f/UPSTREAM_PATCHES.md)
starts at `paradigmxyz/reth` `5e8d676ad52e5846bf3775040c1975576bb1d055`.
It includes the dependency update from [Reth #29405](https://github.com/paradigmxyz/reth/pull/29405).
Re-encoding a signing preimage preserves already-elided proof data.
Wire transactions still reject the elision flag (`0x40`).
The pool also includes [Reth #29466](https://github.com/paradigmxyz/reth/pull/29466).
It skips revalidating code-only dependencies when the block state proves
the code unchanged. Account, storage and fee dependencies still apply.
The interpreter base combines the upstream HASCLAIM fix (`e92a2caa`) and
evm2 #19 at `DogeOS69/evm2` `23386216d0b0f57fceeccd1039ad8fc196244ca2`.
The interpreter includes the proof scan fix from Rimeeeeee/evm2#12.
The adapter requires the first DogeOS patch for checked CREATE endowments
inside the child checkpoint. This pin excludes the frame payer fee hook.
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

Blobs, KZG, BLS12-381, EIP-8288, BAL and EIP-8483 remain disabled.

## Validation

Use Rust 1.100.0 and run `cargo fetch --locked` followed by
`scripts/verify-workspace.sh`. The checks cover source provenance, frozen
fixtures, RocksDB durability, formatting, all workspace targets, Clippy and
the no-default-features build. The wire and importer tests cover rejection of
mismatched bodies followed by delivery of the authentic block.

See PR #72 for results on this revision. These checks do not exercise the
upgrade-consistency harness, a live devnet or SBV/zkVM proving.
