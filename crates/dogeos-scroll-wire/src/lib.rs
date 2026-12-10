//! DogeOS-owned implementation of the inherited `scroll/1` RLPx protocol.

mod admission;
mod config;
mod connection;
mod connections;
mod error;
mod manager;
mod protocol;
mod signature;

pub use admission::{
    MAX_DECODED_BLOCK_BYTES, MAX_PEER_QUEUED_BLOCK_BYTES, MAX_PEER_QUEUED_BLOCKS,
    MAX_QUEUED_BLOCK_BYTES, MAX_QUEUED_BLOCKS,
};
pub use config::ScrollWireConfig;
pub use error::AnnounceBlockError;
pub use manager::{LRU_CACHE_SIZE, ScrollWireEvents, ScrollWireManager};
pub use protocol::{NewBlock, ScrollWireEvent, ScrollWireProtocolHandler};
pub use signature::{BlockSignatureError, signature_hash, verify_block_signature};
