use crate::transaction::frame_gas_price;
use alloy_consensus::{Receipt, TxReceipt};
use alloy_rpc_types_eth::{Log, TransactionReceipt};
use dogeos_protocol_types::ScrollReceiptEnvelope;
use dogeos_reth_primitives::{DogeosPrimitives, ScrollReceipt};
use dogeos_rpc_types::{ScrollTransactionReceipt, ScrollTransactionReceiptFields};
use reth_rpc_convert::transaction::{ConvertReceiptInput, ReceiptConverter};
use reth_rpc_eth_types::{EthApiError, receipt::build_receipt};

/// Converts DogeOS primitive receipts into Scroll-compatible RPC receipts.
#[derive(Debug, Default, Clone)]
#[non_exhaustive]
pub struct ScrollReceiptConverter;

impl ReceiptConverter<DogeosPrimitives> for ScrollReceiptConverter {
    type RpcReceipt = ScrollTransactionReceipt;
    type RpcLog = Log;
    type Error = EthApiError;

    fn convert_log(
        &self,
        log: Log,
        _receipt: &ScrollReceipt,
        _header: &reth_primitives_traits::SealedHeader<alloy_consensus::Header>,
    ) -> Result<Self::RpcLog, Self::Error> {
        Ok(log)
    }

    fn convert_receipts(
        &self,
        inputs: Vec<ConvertReceiptInput<'_, DogeosPrimitives>>,
    ) -> Result<Vec<Self::RpcReceipt>, Self::Error> {
        inputs
            .into_iter()
            .map(|input| Ok(ScrollReceiptBuilder::new(input).build()))
            .collect()
    }
}

/// Builds a Scroll RPC receipt from its Reth conversion context.
#[derive(Debug)]
pub struct ScrollReceiptBuilder {
    pub core_receipt: TransactionReceipt<ScrollReceiptEnvelope<Log>>,
    pub scroll_receipt_fields: ScrollTransactionReceiptFields,
}

impl ScrollReceiptBuilder {
    pub fn new(input: ConvertReceiptInput<'_, DogeosPrimitives>) -> Self {
        let l1_fee = input.receipt.l1_fee();
        let frame_price = frame_gas_price(
            input.tx.inner(),
            input.meta.base_fee.unwrap_or_default(),
            l1_fee,
        );
        let scroll_receipt_fields = ScrollTransactionReceiptFields {
            l1_fee: Some(l1_fee.saturating_to()),
        };
        let mut core_receipt = build_receipt(input, None, |receipt, next_log_index, meta| {
            let map_logs = move |receipt: Receipt| {
                let Receipt {
                    status,
                    cumulative_gas_used,
                    logs,
                } = receipt;
                let logs = Log::collect_for_receipt(next_log_index, meta, logs);
                Receipt {
                    status,
                    cumulative_gas_used,
                    logs,
                }
            };
            match receipt {
                ScrollReceipt::Legacy(receipt) => {
                    ScrollReceiptEnvelope::Legacy(map_logs(receipt.inner).into_with_bloom())
                }
                ScrollReceipt::Eip2930(receipt) => {
                    ScrollReceiptEnvelope::Eip2930(map_logs(receipt.inner).into_with_bloom())
                }
                ScrollReceipt::Eip1559(receipt) => {
                    ScrollReceiptEnvelope::Eip1559(map_logs(receipt.inner).into_with_bloom())
                }
                ScrollReceipt::Eip8141 { receipt, .. } => {
                    let mut logs =
                        Log::collect_for_receipt(next_log_index, meta, receipt.logs().to_vec())
                            .into_iter();
                    ScrollReceiptEnvelope::Eip8141(
                        receipt.map_logs(|_| logs.next().expect("same frame logs")),
                    )
                }
                ScrollReceipt::Eip7702(receipt) => {
                    ScrollReceiptEnvelope::Eip7702(map_logs(receipt.inner).into_with_bloom())
                }
                ScrollReceipt::L1Message(receipt) => {
                    ScrollReceiptEnvelope::L1Message(map_logs(receipt).into_with_bloom())
                }
            }
        });
        if let Some(price) = frame_price {
            core_receipt.effective_gas_price = price;
        }
        Self {
            core_receipt,
            scroll_receipt_fields,
        }
    }

    pub fn build(self) -> ScrollTransactionReceipt {
        ScrollTransactionReceipt {
            inner: self.core_receipt,
            l1_fee: self.scroll_receipt_fields.l1_fee,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ScrollRpcTxConverter;
    use alloy_consensus::{
        Eip658Value, SignableTransaction, TxEip8141, TxLegacy, transaction::Recovered,
    };
    use alloy_eips::eip8141::{
        Frame, FrameLimits, FrameMode, FrameReceiptPayload, TransactionFees,
    };
    use alloy_primitives::{Address, B256, Signature, U256};
    use alloy_rpc_types_eth::TransactionInfo;
    use dogeos_protocol_types::{
        ScrollAdditionalInfo, ScrollTransactionInfo,
        ScrollTransactionReceipt as ConsensusScrollReceipt, ScrollTxEnvelope,
    };
    use reth_primitives_traits::TransactionMeta;
    use reth_rpc_convert::transaction::RpcTxConverter;

    fn frame_transaction(max_fee: U256) -> TxEip8141 {
        // Kasei reserves 12,000 intrinsic + 950 for two frames + 80,050 execution
        // + 10,000 state = 103,000. Alloy adds 6,000 for the value transfer.
        TxEip8141 {
            sender: Address::repeat_byte(1),
            frames: vec![
                Frame {
                    mode: FrameMode::Verify,
                    flags: 3,
                    limits: FrameLimits {
                        execution: 40_000,
                        state: 0,
                    },
                    ..Default::default()
                },
                Frame {
                    mode: FrameMode::Sender,
                    target: Address::repeat_byte(2).into(),
                    value: U256::ONE,
                    limits: FrameLimits {
                        execution: 40_050,
                        state: 10_000,
                    },
                    ..Default::default()
                },
            ],
            fees: TransactionFees {
                max_fee,
                max_priority_fee_per_gas: U256::from(2),
            },
            ..Default::default()
        }
    }

    fn frame_rpc_responses(tx: TxEip8141, l1_fee: U256) -> (serde_json::Value, serde_json::Value) {
        let sender = tx.sender;
        let tx_hash = tx.signature_hash();
        let transaction = ScrollTxEnvelope::from(tx);
        let receipt = ScrollReceipt::Eip8141 {
            receipt: FrameReceiptPayload {
                cumulative_gas_used: 40_000,
                payer: sender,
                frame_receipts: vec![],
            }
            .into(),
            l1_fee,
        };
        let rpc_receipt = ScrollReceiptBuilder::new(ConvertReceiptInput {
            receipt,
            tx: Recovered::new_unchecked(&transaction, sender),
            gas_used: 40_000,
            next_log_index: 0,
            meta: TransactionMeta {
                tx_hash,
                base_fee: Some(10),
                ..Default::default()
            },
        })
        .build();
        let info = ScrollTransactionInfo::new(
            TransactionInfo::default().with_base_fee(10),
            ScrollAdditionalInfo { l1_fee },
        );
        let rpc_tx = ScrollRpcTxConverter
            .convert_rpc_tx(transaction, sender, info)
            .unwrap();
        (
            serde_json::to_value(rpc_receipt).unwrap(),
            serde_json::to_value(rpc_tx).unwrap(),
        )
    }

    #[test]
    fn frame_receipt_and_transaction_reserve_da_before_rounding() {
        // With 103,000 gas reserved, prices 12 and 11 require 1,236,000 and
        // 1,133,000 respectively. One more wei of DA crosses each boundary.
        for (da, expected) in [
            (0, "0xc"),
            (50_000, "0xc"),
            (64_000, "0xc"),
            (64_001, "0xb"),
            (167_000, "0xb"),
            (167_001, "0xa"),
            (200_000, "0xa"),
            (200_001, "0xa"),
        ] {
            let tx = frame_transaction(U256::from(1_300_000));
            let expected_hash = serde_json::to_value(tx.signature_hash()).unwrap();
            let (receipt, transaction) = frame_rpc_responses(tx, U256::from(da));
            assert_eq!(transaction["hash"], expected_hash);
            assert_eq!(receipt["transactionHash"], expected_hash);
            assert_eq!(
                receipt["effectiveGasPrice"], expected,
                "receipt with DA {da}"
            );
            assert_eq!(
                transaction["gasPrice"], expected,
                "transaction with DA {da}"
            );
        }
    }

    #[test]
    fn frame_prices_use_full_da_even_when_rpc_l1_fee_saturates() {
        let da = U256::ONE << 160;
        // Synthetic oversized fields exercise RPC arithmetic independently of
        // the 128-bit admission limit. The remainder buys exactly 11 per gas.
        let tx = frame_transaction(da + U256::from(1_133_000));
        let (receipt, transaction) = frame_rpc_responses(tx, da);
        assert_eq!(receipt["l1Fee"], "0xffffffffffffffffffffffffffffffff");
        assert_eq!(receipt["effectiveGasPrice"], "0xb");
        assert_eq!(transaction["gasPrice"], "0xb");
    }

    #[test]
    fn pending_frame_keeps_the_envelope_fee_estimate() {
        // Without a block base fee the envelope quotes its 109,000 gas reservation.
        let tx = frame_transaction(U256::from(1_090_000));
        let sender = tx.sender;
        let pending = ScrollRpcTxConverter
            .convert_rpc_tx(tx.into(), sender, ScrollTransactionInfo::default())
            .unwrap();
        assert_eq!(serde_json::to_value(pending).unwrap()["gasPrice"], "0xa");
    }

    #[test]
    fn converter_preserves_l1_fee_and_block_metadata() {
        let transaction = ScrollTxEnvelope::Legacy(
            TxLegacy {
                gas_price: 17,
                ..Default::default()
            }
            .into_signed(Signature::test_signature()),
        );
        let receipt = ScrollReceipt::Legacy(ConsensusScrollReceipt::new(
            Receipt {
                status: Eip658Value::Eip658(true),
                cumulative_gas_used: 21_000,
                logs: Vec::new(),
            },
            U256::from(7),
        ));
        let input = ConvertReceiptInput {
            receipt,
            tx: Recovered::new_unchecked(&transaction, Address::repeat_byte(1)),
            gas_used: 21_000,
            next_log_index: 0,
            meta: TransactionMeta {
                tx_hash: B256::repeat_byte(2),
                block_hash: B256::repeat_byte(3),
                block_number: 4,
                index: 5,
                ..Default::default()
            },
        };

        let converted = ScrollReceiptConverter
            .convert_receipts(vec![input])
            .unwrap();
        assert_eq!(converted[0].l1_fee, Some(7));
        assert_eq!(converted[0].inner.effective_gas_price, U256::from(17));
        assert_eq!(converted[0].inner.block_number, Some(4));
        assert_eq!(converted[0].inner.transaction_index, Some(5));
    }
}
