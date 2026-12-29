# Scroll block admission

Before decoding a transaction body, `scroll/1` admission verifies the configured sequencer's
header signature and compares the ordered transaction trie root over borrowed EIP-2718 slices
with that signed header's transactions root. An untrusted relay cannot attach a different body
to an authorized header. Legacy transactions commit their list encoding; typed transactions
commit their type byte and payload without the surrounding RLP string. Trie construction streams
the borrowed slices without allocating a transaction-sized list of references.

Admission reuses `DogeosConsensus::validate_header_shape`: supported headers have empty extra data
and absent withdrawals, blob, beacon-root and requests fields. The small encoded header is capped
at 1 KiB before decoding extra data. Bodies must contain empty ommers and absent withdrawals.
The full consensus validator retains its timestamp, gas and parent checks; admission does not use
the local clock, so clock skew cannot reject announcements or disconnect peers at this stage.

The signing digest and consensus rules are unchanged. Development chains may omit the authorized
signer, as before; the production startup policy still requires it. Root matching on development
chains binds the body to the header but does not authenticate a producer when no signer is set.

Only authenticated bodies enter the global queue of 32 blocks. There is no decoded-size heuristic,
byte semaphore, per-peer quota or reconnect-budget registry. Gas-limit-full access lists and
EIP-7702 authorization lists use the same admission rule as other blocks.

A full queue applies nonblocking backpressure. Each connection retains at most one authenticated
encoded announcement, registers a capacity waker and stops reading more inbound frames until a
slot is available. Full decoding begins only after the slot is reserved. Queue saturation does
not discard that retained block. A debug event records the reason, peer, block number and hash
once per retained announcement, rather than on every capacity poll. Malformed or unauthorized
announcements are rejected with a reason. Network polls process at most 16 frames before yielding.

Application retention is at most 32 decoded queued blocks, one consumed block in the sequential
importer, and one encoded pending announcement per live connection. The existing transport caps
encoded announcements at 16 MiB and has its own ingress budgets. Existing transport overflow,
connection shutdown, Engine payload and execution buffers are outside this queue's guarantee;
this is not a total-process memory bound or a reliable wire-delivery protocol.

Connection establishment and closure update current shared state synchronously, independent of
block consumption, without retaining control-event history. A late close cannot remove a newer
connection for the same peer.

## Workspace API migration

`ScrollWireProtocolHandler::new` returns `ScrollWireEvents` for `ScrollWireManager::new`.
`ScrollWireManager` implements `Stream`: use `StreamExt::next`, and handle `None` on closure.
`ScrollWireEvent` is now a received-block struct constructed with `new`; the dead connection-event
variant and constructor are removed. `connected_peers()` returns a snapshot of owned `PeerId`
values instead of borrowed references. The only queue-limit export is `MAX_QUEUED_BLOCKS`.
These source API changes affect unpublished workspace crates; the wire format is unchanged.
