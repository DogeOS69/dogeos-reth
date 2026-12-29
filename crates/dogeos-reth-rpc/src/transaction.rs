use alloy_consensus::{
    SignableTransaction,
    error::ValueError,
    transaction::{Recovered, TxHashRef},
};
use alloy_primitives::{Address, Bytes, Signature, U256};
use alloy_rpc_types_eth::TransactionInfo;
use dogeos_evm2::{DogeOSEnvelope, DogeOSTransaction, L1FeeInputs};
use dogeos_protocol_types::{ScrollAdditionalInfo, ScrollTransactionInfo, ScrollTxEnvelope};
use dogeos_reth_evm::{ScrollEvmConfig, TX_L1_FEE_PRECISION_U256, frame_execution_fee_cap};
use dogeos_reth_primitives::ScrollReceipt;
use dogeos_rpc_types::{Scroll, ScrollRpcTransaction, ScrollTransactionRequest};
use evm2::ethereum::TxEnvelope;
use reth_errors::ProviderError;
use reth_evm::EvmEnvFor;
use reth_rpc_convert::{
    RpcConverter, TryIntoTxEnv, TxInfoMapper,
    transaction::{RpcTxConverter, SimTxConverter, TxEnvConverter},
};
use reth_rpc_eth_types::EthApiError;
use reth_storage_api::ReceiptProvider;
use std::{convert::Infallible, fmt};

/// Adds receipt-derived Scroll transaction metadata during RPC conversion.
pub struct ScrollTxInfoMapper<Provider>(Provider);

impl<Provider: Clone> Clone for ScrollTxInfoMapper<Provider> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<Provider> fmt::Debug for ScrollTxInfoMapper<Provider> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScrollTxInfoMapper").finish()
    }
}

impl<Provider> ScrollTxInfoMapper<Provider> {
    pub const fn new(provider: Provider) -> Self {
        Self(provider)
    }
}

impl<Provider> TxInfoMapper<ScrollTxEnvelope> for ScrollTxInfoMapper<Provider>
where
    Provider: ReceiptProvider<Receipt = ScrollReceipt>,
{
    type Out = ScrollTransactionInfo;
    type Err = ProviderError;

    fn try_map(
        &self,
        tx: &ScrollTxEnvelope,
        tx_info: TransactionInfo,
    ) -> Result<Self::Out, Self::Err> {
        let additional_info = if tx.is_l1_message() {
            None
        } else {
            self.0
                .receipt_by_hash(*tx.tx_hash())?
                .map(|receipt| ScrollAdditionalInfo {
                    l1_fee: receipt.l1_fee(),
                })
        }
        .unwrap_or_default();
        Ok(ScrollTransactionInfo::new(tx_info, additional_info))
    }
}

/// Reconstructs GASPRICE from the Frame escrow before unused gas is refunded.
pub(super) fn frame_gas_price(tx: &ScrollTxEnvelope, base_fee: u64, l1_fee: U256) -> Option<U256> {
    let frame = tx.as_eip8141()?;
    let price = U256::from(base_fee).saturating_add(frame.fees.max_priority_fee_per_gas);
    Some(price.min(frame_execution_fee_cap(frame, l1_fee)?))
}

/// Converts a consensus Scroll transaction into its RPC response representation.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScrollRpcTxConverter;

impl RpcTxConverter<ScrollTxEnvelope, ScrollRpcTransaction, ScrollTransactionInfo>
    for ScrollRpcTxConverter
{
    type Err = Infallible;

    fn convert_rpc_tx(
        &self,
        tx: ScrollTxEnvelope,
        signer: Address,
        tx_info: ScrollTransactionInfo,
    ) -> Result<ScrollRpcTransaction, Self::Err> {
        let mut rpc =
            ScrollRpcTransaction::from_transaction(Recovered::new_unchecked(tx, signer), tx_info);
        if let Some(base_fee) = tx_info.inner.base_fee
            && let Some(price) =
                frame_gas_price(rpc.as_ref(), base_fee, tx_info.additional_info.l1_fee)
        {
            rpc.inner.effective_gas_price = Some(price);
        }
        Ok(rpc)
    }
}

/// Builds a dummy-signed transaction for `eth_simulateV1`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScrollSimTxConverter;

impl SimTxConverter<ScrollTransactionRequest, ScrollTxEnvelope> for ScrollSimTxConverter {
    type Err = ValueError<ScrollTransactionRequest>;

    fn convert_sim_tx(
        &self,
        request: ScrollTransactionRequest,
    ) -> Result<ScrollTxEnvelope, Self::Err> {
        let transaction = request.build_typed_tx()?;
        let signature = Signature::new(Default::default(), Default::default(), false);
        Ok(transaction.into_signed(signature).into())
    }
}

/// Converts RPC call requests into the transaction environment used by the DogeOS interpreter.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScrollTxEnvConverter;

impl TxEnvConverter<ScrollTransactionRequest, ScrollEvmConfig> for ScrollTxEnvConverter {
    type Error = EthApiError;

    fn convert_tx_env(
        &self,
        request: ScrollTransactionRequest,
        evm_env: &EvmEnvFor<ScrollEvmConfig>,
    ) -> Result<Recovered<DogeOSTransaction>, Self::Error> {
        if request.is_frame_request() && !evm_env.spec.enables(dogeos_evm2::DogeOSSpecId::KASEI) {
            return Err(EthApiError::InvalidParams(
                "frame transactions are not supported before Kasei".into(),
            ));
        }
        if request.is_blob_request() {
            return Err(EthApiError::InvalidParams(
                "blob transactions are not supported".into(),
            ));
        }
        let tx_env: evm2::ethereum::RecoveredTxEnvelope =
            request.into_inner().try_into_tx_env(evm_env)?;
        let signer = tx_env.signer();
        let envelope = match tx_env.into_inner() {
            TxEnvelope::Legacy(tx) => DogeOSEnvelope::Legacy(tx),
            TxEnvelope::Eip2930(tx) => DogeOSEnvelope::Eip2930(tx),
            TxEnvelope::Eip1559(tx) => DogeOSEnvelope::Eip1559(tx),
            TxEnvelope::Eip7702(tx) => DogeOSEnvelope::Eip7702(tx),
            TxEnvelope::Eip8141(tx) => {
                if !tx.blob_versioned_hashes.is_empty() {
                    return Err(EthApiError::InvalidParams(
                        "blob transactions are not supported".into(),
                    ));
                }
                DogeOSEnvelope::Eip8141(tx)
            }
            TxEnvelope::Eip4844(_) => {
                return Err(EthApiError::InvalidParams(
                    "blob transactions are not supported".into(),
                ));
            }
        };
        // Model Feynman+ RPC requests as zero-L1-fee simulations without
        // synthesizing a signed transaction or changing the caller: empty RLP bytes,
        // the precision ratio, and a zero compressed size satisfy the Feynman
        // (ratio >= precision) and Galileo (compressed_size <= rlp_len) fee-handler
        // invariants and drive the L1 cost to zero.
        Ok(Recovered::new_unchecked(
            DogeOSTransaction {
                envelope,
                l1_fee: L1FeeInputs {
                    rlp_bytes: Some(Bytes::new()),
                    compression_ratio: Some(TX_L1_FEE_PRECISION_U256),
                    compressed_size: Some(0),
                },
            },
            signer,
        ))
    }
}

/// Fully assembled conversion pipeline for the DogeOS `eth_` RPC API.
pub type DogeosRpcConverter<Provider> = RpcConverter<
    Scroll,
    ScrollEvmConfig,
    crate::ScrollReceiptConverter,
    (),
    ScrollTxInfoMapper<Provider>,
    ScrollSimTxConverter,
    ScrollRpcTxConverter,
    ScrollTxEnvConverter,
>;

/// Builds the conversion pipeline used by the DogeOS node RPC component.
pub fn dogeos_rpc_converter<Provider>(provider: Provider) -> DogeosRpcConverter<Provider> {
    RpcConverter::new(crate::ScrollReceiptConverter)
        .with_mapper(ScrollTxInfoMapper::new(provider))
        .with_sim_tx_converter(ScrollSimTxConverter)
        .with_rpc_tx_converter(ScrollRpcTxConverter)
        .with_tx_env_converter(ScrollTxEnvConverter)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_consensus::{SignableTransaction, TxLegacy};

    #[test]
    fn sim_converter_reports_blob_requests_as_unsupported() {
        let request = ScrollTransactionRequest::default()
            .transaction_type(3)
            .to(Address::repeat_byte(1))
            .gas_limit(21_000)
            .nonce(0)
            .max_fee_per_gas(10)
            .max_priority_fee_per_gas(1);
        let error = ScrollSimTxConverter.convert_sim_tx(request).unwrap_err();
        assert_eq!(error.to_string(), "blob transactions are not supported");
    }

    #[test]
    fn frame_calls_are_rejected_before_kasei() {
        use dogeos_chainspec::DOGEOS_MAINNET;
        use reth_chainspec::EthChainSpec;
        use reth_evm::ConfigureEvm;

        let config = ScrollEvmConfig::dogeos(DOGEOS_MAINNET.clone());
        let env = config.evm_env(DOGEOS_MAINNET.genesis_header()).unwrap();
        let typed = ScrollTransactionRequest::default().transaction_type(6);
        let mut untyped = ScrollTransactionRequest::default();
        untyped.as_mut().frames = Some(Vec::new());
        for request in [typed, untyped] {
            let error = ScrollTxEnvConverter
                .convert_tx_env(request.clone(), &env)
                .unwrap_err();
            assert_eq!(
                error.to_string(),
                "frame transactions are not supported before Kasei"
            );
        }
    }

    #[test]
    fn frame_requests_convert_at_kasei_without_outer_signatures() {
        let payload = alloy_consensus::TxEip8141 {
            chain_id: 20,
            sender: Address::repeat_byte(0xa0),
            frames: vec![alloy_eips::eip8141::Frame::default()],
            ..Default::default()
        };
        let request: ScrollTransactionRequest =
            dogeos_protocol_types::ScrollTypedTransaction::Eip8141(payload.clone()).into();
        let env = dogeos_reth_evm::ScrollEvmEnv::new(
            dogeos_evm2::DogeOSSpecId::KASEI,
            Default::default(),
            20,
        );
        let converted = ScrollTxEnvConverter
            .convert_tx_env(request.clone(), &env)
            .unwrap();
        assert_eq!(converted.signer(), payload.sender);
        assert!(matches!(
            converted.inner().envelope,
            DogeOSEnvelope::Eip8141(_)
        ));
        let mut blob = request.clone();
        blob.as_mut().max_fee_per_blob_gas = Some(1);
        let error = ScrollTxEnvConverter.convert_tx_env(blob, &env).unwrap_err();
        assert_eq!(error.to_string(), "blob transactions are not supported");
        assert!(matches!(
            ScrollSimTxConverter.convert_sim_tx(request).unwrap(),
            ScrollTxEnvelope::Eip8141(_)
        ));
    }

    #[test]
    fn rpc_converter_uses_the_supplied_recovered_signer() {
        let transaction =
            ScrollTxEnvelope::Legacy(TxLegacy::default().into_signed(Signature::test_signature()));
        let signer = Address::repeat_byte(9);
        let rpc = ScrollRpcTxConverter
            .convert_rpc_tx(transaction, signer, ScrollTransactionInfo::default())
            .unwrap();
        assert_eq!(rpc.inner.inner.signer(), signer);
    }

    #[test]
    fn simulate_converter_dummy_signs_a_complete_request() {
        let mut request = ScrollTransactionRequest::default()
            .transaction_type(0)
            .gas_limit(21_000)
            .nonce(0)
            .to(Address::repeat_byte(1));
        request.as_mut().chain_id = Some(1);
        request.as_mut().gas_price = Some(1);
        request.as_mut().value = Some(U256::ZERO);

        assert!(matches!(
            ScrollSimTxConverter.convert_sim_tx(request).unwrap(),
            ScrollTxEnvelope::Legacy(_)
        ));
    }

    #[test]
    fn call_converter_preserves_caller_and_sets_scroll_simulation_metadata() {
        use dogeos_chainspec::DOGEOS_MAINNET;
        use reth_chainspec::EthChainSpec;
        use reth_evm::ConfigureEvm;

        let caller = Address::repeat_byte(0x42);
        let config = ScrollEvmConfig::dogeos(DOGEOS_MAINNET.clone());
        let evm_env = config.evm_env(DOGEOS_MAINNET.genesis_header()).unwrap();

        let converted = ScrollTxEnvConverter
            .convert_tx_env(ScrollTransactionRequest::default().from(caller), &evm_env)
            .unwrap();

        assert_eq!(converted.signer(), caller);
        assert_eq!(converted.l1_fee.rlp_bytes, Some(Bytes::new()));
        assert_eq!(
            converted.l1_fee.compression_ratio,
            Some(TX_L1_FEE_PRECISION_U256)
        );
        assert_eq!(converted.l1_fee.compressed_size, Some(0));
    }

    #[test]
    fn call_converter_rejects_unsupported_blob_transactions() {
        use dogeos_chainspec::DOGEOS_MAINNET;
        use reth_chainspec::EthChainSpec;
        use reth_evm::ConfigureEvm;

        let config = ScrollEvmConfig::dogeos(DOGEOS_MAINNET.clone());
        let env = config.evm_env(DOGEOS_MAINNET.genesis_header()).unwrap();
        let request = ScrollTransactionRequest::default()
            .transaction_type(3)
            .to(Address::repeat_byte(1));
        let error = ScrollTxEnvConverter
            .convert_tx_env(request, &env)
            .unwrap_err();
        assert_eq!(error.to_string(), "blob transactions are not supported");
    }

    #[test]
    fn converted_request_executes_under_supported_specs() {
        use alloy_consensus::Header;
        use alloy_rpc_types_eth::TransactionInput;
        use dogeos_chainspec::{DOGEOS_CHIKYU, DOGEOS_MAINNET};
        use evm2::evm::{CacheDB, EmptyDB};
        use reth_evm::{ConfigureEvm, Evm};

        let caller = Address::repeat_byte(0x42);
        let callee = Address::repeat_byte(0x11);
        let calldata = Bytes::from_static(&[0xab, 0xcd, 0xef, 0x01]);

        // Chikyu's historical checkpoint uses Feynman (compression-ratio branch).
        // Mainnet activates Tsuki at genesis, using the Galileo+ compressed-size branch. A zero base fee
        // keeps gas cost at zero, so a zero-balance caller can only reach `Success`
        // when the Scroll L1 fee handler consumes the simulation metadata and computes
        // a zero L1 cost -- a missing field would instead error or panic there. This is
        // handler-compatibility coverage, not a proof of fee economics: the empty test
        // database leaves every L1 oracle parameter at zero.
        let cases = [
            (
                DOGEOS_CHIKYU.clone(),
                Header {
                    number: 6_777_906,
                    timestamp: 1_785_892_970,
                    gas_limit: 30_000_000,
                    base_fee_per_gas: Some(0),
                    ..Default::default()
                },
                "feynman",
            ),
            (
                DOGEOS_MAINNET.clone(),
                Header {
                    gas_limit: 30_000_000,
                    base_fee_per_gas: Some(0),
                    ..Default::default()
                },
                "tsuki",
            ),
        ];

        for (chain_spec, header, label) in cases {
            let config = ScrollEvmConfig::dogeos(chain_spec);
            let evm_env = config.evm_env(&header).unwrap();

            let request = ScrollTransactionRequest::default()
                .from(caller)
                .to(callee)
                .gas_limit(1_000_000)
                .input(TransactionInput::new(calldata.clone()));
            let converted = ScrollTxEnvConverter
                .convert_tx_env(request, &evm_env)
                .unwrap();

            let mut state = CacheDB::new(EmptyDB::default());
            let mut evm = config.evm_with_env(&mut state, evm_env);
            let result = evm
                .transact_commit(&converted)
                .unwrap_or_else(|error| panic!("{label} execution errored: {error:?}"));

            assert!(
                result.is_success(),
                "{label} execution did not succeed: {result:?}",
            );
        }
    }
}
