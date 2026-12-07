# dogeos-protocol-types

Scroll consensus interface.

This crate contains constants, types, and functions for implementing Scroll EL consensus and communication. This
includes an extended `ScrollTxEnvelope` type with l1 messages.

In general a type belongs in this crate if it exists in the `alloy-consensus` crate, but was modified from the base Ethereum protocol in Scroll.
For consensus types that are not modified by Scroll, the `alloy-consensus` types should be used instead.

The protocol interface uses independent Alloy `2.5` API and primitives `1.6`
compatibility ranges. It does not inherit the Reth workspace's exact dependency
pins; this workspace resolves the API family to `2.5.0` and primitives to `1.6.1`.
Reth integration remains opt-in through `reth-compat` and `reth-codec`.

## Provenance

Much of this code was ported from [reth-primitives] as part of ongoing alloy migrations.

[reth-primitives]: https://github.com/paradigmxyz/reth/tree/main/crates/primitives

The optional `reth-evm2` feature implements native Reth transaction conversion for
`dogeos-evm2::DogeOSTransaction`. It preserves all five envelope variants, signed
EIP-7702 authorizations, supplied encoded bytes, and the outer recovered signer
(including authenticated L1 senders). The default protocol crate has no EVM/Reth
execution dependency. Compression inputs are completed by the node's guarded EVM
wrapper, which retains explicitly supplied compression metadata.
