# Scroll block admission

Inbound `scroll/1` announcements have local resource limits. The wire format and signing digest
are unchanged. The network builder supplies the same authorized signer used by the importer;
development chains may leave that signer unset, as before.

Before reserving queue capacity, admission borrows the RLP framing, decodes a header of at most
1 KiB, applies `DogeosConsensus` header validation, and verifies signature authority. Supported
headers have empty extra data and no withdrawals, blob, beacon-root or requests fields. Bodies
must have empty ommers and no withdrawals. The transaction body is not decoded at this stage.

Admission then walks the borrowed transaction RLP, including the inner lists of typed envelopes.
It rejects nesting deeper than eight lists and computes a conservative decoded-allocation charge.
The full body is decoded only after nonblocking reservation of every applicable count/byte limit.

| Limit | Default |
| --- | ---: |
| One block's decoded-allocation charge | 64 MiB |
| Global queued/decoding charge | 256 MiB (four maximum-size blocks) |
| Global queued/decoding block count | 32 |
| One peer's queued/decoding charge | 64 MiB |
| One peer's queued/decoding block count | 4 |
| Encoded announcement | 16 MiB (transport ceiling) |

The charge is `sizeof(QueuedBlock) + 2 * encoded_length + 4 * sizeof(Transaction) * tx_count
+ 4 * max(sizeof(Header), sizeof(Transaction)) * rlp_node_count`. The two encoded lengths allow
for copied byte inputs and the temporary encoding used to hash an L1-message transaction. Each
nested RLP item is charged at four times the largest element size, covering the decoder's minimum
vector capacity, spare capacity, simultaneous old/new buffers during growth, and allocation
overhead. Compile-time assertions check access-list, storage-key and authorization element sizes.
Checked arithmetic and the 64 MiB ceiling apply during the walk. This intentionally overestimates
retention; it is not a measurement of process RSS.

The limit comfortably admits the usual 120 KiB transaction-input budget and hundreds of ordinary
transactions. A sufficiently dense or unusually large block can exceed this local limit even if
its header is signed. These are gossip admission limits, not new consensus rules.

Overflow drops the announcement without waiting or disconnecting the peer. Decode failure,
queue disposal and consumption release all reservations. Queued blocks retain their peer budget
across reconnects, so reconnecting with the same peer identity cannot reset an outstanding quota.
The network poll processes at most 16 inbound frames before yielding.

The global charge covers queued blocks and blocks currently decoding. The sequential importer
may additionally hold one consumed block with a charge of at most 64 MiB. Existing transport,
Engine payload and execution buffers remain outside this application queue budget.

Connection establishment and closure update a shared current-connection registry synchronously.
They do not use the block queue or accumulate an event history. A late close cannot remove a newer
connection for the same peer. Expired peer-budget metadata is removed as connections change.
