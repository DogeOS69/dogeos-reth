use alloy_primitives::Signature;
use dogeos_reth_primitives::DogeosBlock;
use reth_network_api::PeerId;

/// A received block. Network admission authenticates its header and transaction root.
#[derive(Debug)]
pub struct ScrollWireEvent {
    pub peer_id: PeerId,
    pub block: DogeosBlock,
    pub signature: Signature,
}

impl ScrollWireEvent {
    pub const fn new(peer_id: PeerId, block: DogeosBlock, signature: Signature) -> Self {
        Self {
            peer_id,
            block,
            signature,
        }
    }
}
