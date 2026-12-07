# Dependency audit

Phase B upgrades the A1 node at `d2682fcc6` to Reth **v2.11.0** and the guarded
`dogeos-evm2` adapter atop A2 PR1. Rust **1.100.0** is the build/CI toolchain;
workspace and adapter declare a **1.100** minimum. REVM and alloy-evm are removed
from the node dependency graph. A1 remains an external differential oracle.

## Selected graph

| Component | Selection |
| --- | --- |
| Upstream Reth | v2.11.0 / `b9abbcc1b982755baa9021e6874e2e58936ca65f` |
| DogeOS Reth compatibility fork | `d0413bccbc0c08829ae42f4d9bc65d8ddddedb51` |
| DogeOS evm2 adapter | `bf56f7fd0bcaf47846342e1b3c319c1e66cbd4e1` |
| evm2 / macros / inspectors | `66687c18b34d3bdbb899f5eb7605070615c03475` |
| Reth core crates | `275ce4cf5befeb9f1e8acd935ff2882d2d25fc61` / API 0.8.2 |
| Alloy API | 2.5.0 |
| Alloy primitives / Solidity types | 1.6.1 |
| alloy-trie | 0.9.9 |
| curve25519-dalek | 5.1.0 |
| DA encoder | `54929786434f00efd00431517a332f1ec8ca58d4` (unchanged) |

Consumers must repeat root patches: dependency manifests do not propagate their
`[patch]` tables. The node mirrors the five reth-core patches and redirects
`https://github.com/alloy-rs/evm2` to the exact DaniPopes source used by upstream
Reth. The optional unused evm2-jit patch is omitted from this consumer because
no JIT feature is selected. There must be exactly one evm2 execution family.

`scripts/verify-dependency-graph.sh` checks exact core/evm2 sources, immutable full
Reth/adapter git revisions, one Alloy family, no REVM/alloy-evm packages, no
non-workspace path packages, and the complete git-source allowlist. Development
paths deliberately fail this release gate; the reviewed forks are now published
and pinned. The existing frozen fixture manifest check remains required.

`dogeos-protocol-types` retains independent compatible Alloy version ranges and
no default Reth/EVM integration. Its optional `reth-evm2` feature supplies native
Reth conversion for all five envelopes. The recovered signer remains in the
outer `Recovered`; EIP-7702 authorizations remain signed. DA compression stays in
the node EVM wrapper, which fills missing inputs while retaining explicit cached
values. RPC call simulation retains the established zero-L1-fee metadata.

## Remaining security qualification blockers

The compatible curve25519-dalek 5.1.0 update is selected. Four Reth dependency
blockers remain: crypto-bigint 0.5.5, chrono, humantime, and pin-utils. Broader
cryptographic migration and unmaintained-package replacement are deferred.

The unchanged DA encoder requires zstd **0.13.3**, retaining
[RUSTSEC-2026-0391](https://rustsec.org/advisories/RUSTSEC-2026-0391). Updated
zstd-safe/sys packages do not apply the high-level wrapper fix in zstd 0.13.4.
The DA helper's fresh encoder does not remove the package advisory or prove
whole-graph non-reachability. The Reth 2.11 zstd 0.14 / zstd-safe 8 branch also
initially selected zstd-sys 2.2.0, which fails to compile zstd-safe 7.4.0's
experimental copy-context calls. The consumer lockfile instead selects the
release-compatible Reth zstd 0.14.3 /
zstd-safe 8.2.0 plus DA zstd-safe 7.4.0 and zstd-sys 2.1.2+zstd.1.5.7. The
dependency guard enforces these selections; the DA encoder and its expected
output are unchanged.

No security exception, audit ignore, fixture relaxation, new hardfork, BAL, or
slot activation is authorized. Passing compilation and regressions does not
establish a passing security audit.

## Validation evidence

With Rust 1.100.0, debug info disabled, three Cargo jobs and `target-node`:

- Protocol tests with `reth-evm2`: **28 passed**, including all five conversions,
  signed authorizations, recovered senders and authoritative encoded retention.
- Targeted all-target checks and **82 tests** passed for chainspec, primitives,
  consensus, engine, Scroll wire and RPC types.
- Protocol `--no-default-features` check passed without EVM integration.
- Frozen fixture manifest verification passed without changing fixture bytes.
- Targeted node/payload/RPC/txpool all-target checks and **108 tests** passed
  (40 / 24 / 15 / 29), including state-dependent fees, pool rewind/restart behavior,
  code-witness budgets and native RPC simulation metadata.
- Formatting and the locked Reth 2.11 RocksDB synchronous-write audit passed.
- Final `scripts/verify-workspace.sh` passed on the immutable graph: **304 tests**,
  zero failed/ignored; formatting, exact source provenance, unchanged fixtures,
  RocksDB durability source inspection, all-target checks, Clippy with warnings
  denied, and no-default-features check passed.
- Main's seven-block runtime differential remains pending; compilation and unit
  tests do not establish runtime-oracle parity or security qualification.

The final required gate is:

```sh
CARGO_TARGET_DIR=target-node CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=3 \
  rustup run 1.100.0 scripts/verify-workspace.sh
```

This runs formatting, immutable source provenance, frozen fixtures, actual Reth
RocksDB synchronous-write inspection, all-target checks/tests/Clippy, and explicit
feature selection. Final runtime differential replay is coordinated separately.
