# Local DogeOS upgrade parity

Run with Python 3.11+, Git and Foundry `cast`. Supply immutable copies of the three prebuilt executables, the exact wrapper commits used to build them, and the complete baseline generator output. The corpus directory must contain `SHA256SUMS`, `provenance.json`, the seven witness files, and all seven files under `node/payloads/`.

```sh
python3 -B scripts/upgrade-consistency/run.py \
  --baseline "$BASELINE_BIN" "$BASELINE_REPO" 304bef877139b24ce9713c84c67949913e090be0 \
  --a1 "$A1_BIN" "$A1_REPO" "$A1_WRAPPER_SHA" \
  --b "$B_BIN" "$B_REPO" "$B_WRAPPER_SHA" \
  --genesis "$BASELINE_REPO/scripts/tsuki-witness-corpus/genesis.json" \
  --corpus "$BASELINE_CORPUS" \
  --build-receipts "$BUILD_RECEIPTS" \
  --out "$NEW_OUTPUT_DIRECTORY"
```

## Build receipts

Have the build coordinator record each receipt after the successful locked build of its specified wrapper commit and after copying the finished binary. Use `baseline.json`, `a1.json`, and `b.json` in the receipts directory. Each JSON object has these fields.

| Field | Value |
| --- | --- |
| `schemaVersion` | JSON number `1` |
| `binarySha256` | SHA-256 of the supplied executable |
| `wrapperCommit` | Full Git SHA of the wrapper tree used for the build |
| `cargoLockSha256` | SHA-256 of `git -C "$REPO" show "$WRAPPER_SHA:Cargo.lock"` |
| `rethCommit` | Full pinned Reth SHA reported by the binary's `--version` |
| `buildLog` | Build log path, absolute or relative to the receipt |
| `buildLogSha256` | SHA-256 of the build log |

The binary embeds the Reth commit. The receipt supplies the build coordinator's attestation of the wrapper commit and compiled artifact. Preflight verifies the receipt against the executable, the embedded Reth SHA, the committed lock, and the recorded build log. The approved Reth sources are explicitly listed in `run.py`.

The baseline retains `tsuki-v0.14` at
`005acc083ccad7c6d76b28e2da8cbe7593cc3a14`. A1 accepts its historical
`rev=a4fa1c2dc4a97264af1078b6f412f27db07cb53c` source or
`tsuki-v0.14.4-reth-v2.8.1` at `490ae46caecc12850ef0fc5e8c2737a2025ddbad`.
Phase B accepts its historical `rev=a5c9d8806d2aba65b95154dcc3d512ec92bf1fe5`
source or `tsuki-v0.14.4-reth-v2.11.0` at
`0d49e1a7227e1ec938ed67cbfbe3656061693c54`. Each lockfile must select exactly
one approved source, and its resolved commit must match the binary and receipt.

Existing build receipts and `RESULTS.md` retain the historical build identities.
The tag commits add only Reth branch reference documentation. A run using a
tagged build requires its own matching wrapper commit, executable, build log
and receipt.

## Run coverage

The harness connects each pair of nodes over standard RLPx on loopback and verifies the negotiated eth sessions through `admin_peers`. Each node builds from the corpus payload's committed transaction bytes and the generator's Engine V1 attributes. Block 3 in the baseline corpus contains the L1 message. The signed transfer also supplied to the original generator did not appear in the committed payload. The harness separately submits the first signed transaction to each local pool and checks inclusion in the forced block.

The report records exact payloads, RPC blocks, receipts and logs, genesis-allocated account balances and nonces, storage slots declared in genesis, and the system config slot 101 and its proof. Witness comparisons sort the top-level `state`, `codes`, and `keys` arrays with duplicate entries retained. Forkchoice build comparisons use the status and retain the raw opaque payload IDs in the report. Pending is expected to use the fixture parent's timestamp. The simulation request leaves the timestamp unset to exercise each node's default. The harness checks call success and the legacy timestamp separately and compares both RPC responses in full.

The persisted-chain scenario checks Engine persistence completion at block 7 before selecting block 4, with safe and finalized hashes anchored at genesis. It checks disk completion at block 4 and RPC visibility of removed heights and receipts, restarts the same datadirs at block 4, replays blocks 5–7, and restarts again at block 7. A second set of fresh nodes exercises non-canonical-parent imports. Both import paths check a rehashed wrong base fee and require rejection for the fee rule.

`comparison.json` contains raw observations, JSON Pointer paths for differences, input and executable hashes, peer identities, persistence evidence, and related log filenames. Exit code 0 means the requested comparisons and assertions passed. Exit code 1 means at least one recorded difference or assertion failed. Exit code 2 means the result was inconclusive. The harness keeps logs and the report under the new output directory and removes its temporary datadirs and credentials after shutdown. The checks cover the supplied seven-block fixture and the listed RPC and recovery paths.

See [the three-way run results](RESULTS.md) for the tested revisions and recorded differences.
