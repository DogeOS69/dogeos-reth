//! Optional native Reth transaction conversion. Compression belongs to the node executor.

use crate::ScrollTxEnvelope;
use alloy_consensus::transaction::Recovered;
use alloy_eips::eip2718::Encodable2718;
use alloy_primitives::TxKind;
use dogeos_evm2::{DogeOSEnvelope, DogeOSTransaction, L1FeeInputs, L1Message};
use reth_evm::{FromRecoveredTx, FromTxWithEncoded};

impl FromRecoveredTx<ScrollTxEnvelope> for DogeOSTransaction {
    fn from_recovered_tx(tx: Recovered<ScrollTxEnvelope>) -> Self {
        let encoded = tx.encoded_2718().into();
        let envelope = into_evm_envelope(tx.into_inner());
        Self {
            envelope,
            l1_fee: L1FeeInputs {
                rlp_bytes: Some(encoded),
                ..Default::default()
            },
        }
    }
}

impl FromTxWithEncoded<ScrollTxEnvelope> for DogeOSTransaction {
    fn from_tx_with_encoded(
        tx: alloy_eips::eip2718::WithEncoded<Recovered<ScrollTxEnvelope>>,
    ) -> Self {
        let encoded = tx.encoded_bytes().clone();
        Self {
            envelope: into_evm_envelope(tx.1.into_inner()),
            l1_fee: L1FeeInputs {
                rlp_bytes: Some(encoded),
                ..Default::default()
            },
        }
    }
}

fn into_evm_envelope(tx: ScrollTxEnvelope) -> DogeOSEnvelope {
    match tx {
        ScrollTxEnvelope::Legacy(tx) => DogeOSEnvelope::Legacy(tx.into_parts().0),
        ScrollTxEnvelope::Eip2930(tx) => DogeOSEnvelope::Eip2930(tx.into_parts().0),
        ScrollTxEnvelope::Eip1559(tx) => DogeOSEnvelope::Eip1559(tx.into_parts().0),
        ScrollTxEnvelope::Eip8141(tx) => DogeOSEnvelope::Eip8141(tx.into_inner()),
        ScrollTxEnvelope::Eip7702(tx) => DogeOSEnvelope::Eip7702(tx.into_parts().0.into()),
        ScrollTxEnvelope::L1Message(tx) => DogeOSEnvelope::L1Message(L1Message {
            to: TxKind::Call(tx.to),
            gas_limit: tx.gas_limit,
            value: tx.value,
            input: tx.input.clone(),
            ..Default::default()
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TxL1Message;
    use alloy_consensus::{
        Sealable, SignableTransaction, TxEip1559, TxEip2930, TxEip7702, TxLegacy,
    };
    use alloy_eips::{eip2718::WithEncoded, eip7702::Authorization};
    use alloy_primitives::{Address, Bytes, Signature, U256};

    #[test]
    fn native_conversion_preserves_all_envelopes_signers_and_signed_authorizations() {
        let signer = Address::repeat_byte(0x42);
        let authorization = Authorization {
            chain_id: U256::from(99),
            address: Address::repeat_byte(0x77),
            nonce: 12,
        }
        .into_signed(Signature::test_signature());
        let authorization_tx = TxEip7702 {
            authorization_list: alloc::vec![authorization.clone()],
            ..Default::default()
        };
        let transactions = [
            ScrollTxEnvelope::Legacy(TxLegacy::default().into_signed(Signature::test_signature())),
            ScrollTxEnvelope::Eip2930(
                TxEip2930::default().into_signed(Signature::test_signature()),
            ),
            ScrollTxEnvelope::Eip1559(
                TxEip1559::default().into_signed(Signature::test_signature()),
            ),
            ScrollTxEnvelope::Eip7702(authorization_tx.into_signed(Signature::test_signature())),
            ScrollTxEnvelope::L1Message(
                TxL1Message {
                    sender: signer,
                    to: Address::repeat_byte(0x12),
                    gas_limit: 123_456,
                    value: U256::from(789),
                    input: Bytes::from_static(b"L1 authenticated message"),
                    ..Default::default()
                }
                .seal_slow(),
            ),
        ];
        for (transaction, expected_type) in transactions.into_iter().zip([0, 1, 2, 4, 0x7e]) {
            let encoded = Bytes::from(transaction.encoded_2718());
            let recovered = Recovered::new_unchecked(transaction, signer);
            let converted = Recovered::<DogeOSTransaction>::from_recovered_tx(recovered.clone());
            assert_eq!(converted.signer(), signer);
            assert_eq!(
                alloy_eips::eip2718::Typed2718::ty(converted.inner()),
                expected_type
            );
            assert_eq!(converted.l1_fee.rlp_bytes, Some(encoded.clone()));
            assert_eq!(converted.l1_fee.compressed_size, None);
            assert_eq!(converted.l1_fee.compression_ratio, None);
            if let DogeOSEnvelope::Eip7702(tx) = &converted.envelope {
                assert_eq!(
                    alloy_consensus::Transaction::authorization_list(tx),
                    Some([authorization.clone()].as_slice())
                );
            }
            if let DogeOSEnvelope::L1Message(tx) = &converted.envelope {
                assert_eq!(tx.to, TxKind::Call(Address::repeat_byte(0x12)));
                assert_eq!(tx.gas_limit, 123_456);
                assert_eq!(tx.value, U256::from(789));
                assert_eq!(tx.input, Bytes::from_static(b"L1 authenticated message"));
            }
            // Supplied encodings are authoritative; do not silently re-encode them.
            let supplied = Bytes::from_static(b"original encoded envelope");
            let converted = Recovered::<DogeOSTransaction>::from_tx_with_encoded(WithEncoded::new(
                supplied.clone(),
                recovered,
            ));
            assert_eq!(converted.signer(), signer);
            assert_eq!(converted.l1_fee.rlp_bytes, Some(supplied));
        }
    }
}
