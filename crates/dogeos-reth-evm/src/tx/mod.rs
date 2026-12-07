//! DogeOS transaction conversion and exact DA compression inputs.

use dogeos_evm2::DogeOSTransaction;

mod compression;
pub use compression::{
    FromTxWithCompressionInfo, ToTxWithCompressionInfo, WithCompressionInfo,
    compute_compressed_size, compute_compression_ratio,
};

/// Native transaction environment. The recovered signer travels with it in `Recovered`.
pub type ScrollTransactionIntoTxEnv = DogeOSTransaction;

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_consensus::{Sealable, Transaction, transaction::Recovered};
    use alloy_eips::{Encodable2718, Typed2718};
    use alloy_primitives::{U256, address, bytes};
    use dogeos_protocol_types::{L1_MESSAGE_TRANSACTION_TYPE, ScrollTxEnvelope, TxL1Message};
    use reth_evm::FromRecoveredTx;

    #[test]
    fn l1_message_maps_to_unsigned_zero_fee_scroll_transaction() {
        let sender = address!("1111111111111111111111111111111111111111");
        let recipient = address!("2222222222222222222222222222222222222222");
        let tx = ScrollTxEnvelope::L1Message(
            TxL1Message {
                queue_index: 7,
                gas_limit: 100_000,
                to: recipient,
                value: U256::from(42),
                sender,
                input: bytes!("deadbeef"),
            }
            .seal_slow(),
        );

        let encoded = tx.encoded_2718();
        let recovered =
            Recovered::<DogeOSTransaction>::from_recovered_tx(Recovered::new_unchecked(tx, sender));
        assert_eq!(recovered.signer(), sender);
        let env = recovered.inner();

        assert_eq!(env.ty(), L1_MESSAGE_TRANSACTION_TYPE);
        assert_eq!(env.to(), Some(recipient));
        assert_eq!(env.max_fee_per_gas(), 0);
        assert_eq!(env.effective_gas_price(None), 0);
        assert_eq!(env.nonce(), 0);
        assert_eq!(env.l1_fee.rlp_bytes, Some(encoded.into()));
        assert!(env.l1_fee.compression_ratio.is_none());
        assert!(env.l1_fee.compressed_size.is_none());
    }
}
