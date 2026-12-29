use alloy_consensus::{
    Transaction, Typed2718,
    transaction::{Recovered, TxHashRef},
};
use alloy_eips::{
    eip2718::Encodable2718,
    eip2930::AccessList,
    eip4844::{BlobTransactionValidationError, env_settings::KzgSettings},
    eip7594::BlobTransactionSidecarVariant,
    eip7702::SignedAuthorization,
};
use alloy_primitives::{Address, B256, Bytes, TxHash, TxKind, U256};
use dogeos_protocol_types::{ScrollPooledTransaction, ScrollTransaction};
use dogeos_reth_primitives::ScrollTransactionSigned;
use reth_primitives_traits::{InMemorySize, SignedTransaction};
use reth_transaction_pool::{
    EthBlobTransactionSidecar, EthPoolTransaction, EthPooledTransaction, PoolTransaction,
};
use std::sync::{Arc, OnceLock};

/// Pool wrapper that caches the exact EIP-2718 bytes required by DogeOS fee accounting.
#[derive(Debug, Clone, derive_more::Deref)]
pub struct DogeosPooledTransaction<Cons = ScrollTransactionSigned, Pooled = ScrollPooledTransaction>
{
    #[deref]
    inner: EthPooledTransaction<Cons>,
    pooled: core::marker::PhantomData<Pooled>,
    encoded_2718: OnceLock<Bytes>,
    // Reth exposes its cached network hash only on Ethereum's concrete pool type.
    frame_network_hash: OnceLock<TxHash>,
    // Only the pool sees this cap. The signed envelope and payer reservation stay intact.
    frame_execution_cap: Option<U256>,
}

impl<Cons: SignedTransaction, Pooled> DogeosPooledTransaction<Cons, Pooled> {
    pub fn new(transaction: Recovered<Cons>, encoded_length: usize) -> Self {
        Self {
            inner: EthPooledTransaction::new(transaction, encoded_length),
            pooled: core::marker::PhantomData,
            encoded_2718: OnceLock::new(),
            frame_network_hash: OnceLock::new(),
            frame_execution_cap: None,
        }
    }

    pub fn encoded_2718(&self) -> &Bytes {
        self.encoded_2718
            .get_or_init(|| self.inner.transaction().encoded_2718().into())
    }
}

/// Pool transactions whose execution budget can be repriced after frame validation.
pub trait DogeosPoolTransaction: EthPoolTransaction + ScrollTransaction {
    /// Canonical envelope bytes used to compute the DA charge.
    fn da_bytes(&self) -> &Bytes;

    /// Sets the per-gas execution cap after reserving the canonical head's DA fee.
    fn set_frame_execution_cap(&mut self, cap: U256);
}

impl<Cons: SignedTransaction, Pooled> DogeosPoolTransaction
    for DogeosPooledTransaction<Cons, Pooled>
where
    Self: EthPoolTransaction + ScrollTransaction,
{
    fn da_bytes(&self) -> &Bytes {
        self.encoded_2718()
    }

    fn set_frame_execution_cap(&mut self, cap: U256) {
        self.frame_execution_cap = Some(cap);
    }
}

impl<Cons, Pooled> PoolTransaction for DogeosPooledTransaction<Cons, Pooled>
where
    Cons: SignedTransaction + From<Pooled>,
    Pooled: SignedTransaction + TryFrom<Cons, Error: core::error::Error>,
{
    type TryFromConsensusError = <Pooled as TryFrom<Cons>>::Error;
    type Consensus = Cons;
    type Pooled = Pooled;

    fn pooled_into_consensus(tx: Self::Pooled) -> Self::Consensus {
        tx.into()
    }

    fn clone_into_consensus(&self) -> Recovered<Self::Consensus> {
        self.inner.transaction().clone()
    }

    fn consensus_ref(&self) -> Recovered<&Self::Consensus> {
        self.inner.transaction().as_recovered_ref()
    }

    fn into_consensus(self) -> Recovered<Self::Consensus> {
        self.inner.transaction
    }

    fn from_pooled(transaction: Recovered<Self::Pooled>) -> Self {
        let encoded_length = transaction.encode_2718_len();
        let network_hash = transaction
            .frame_transaction()
            .map(|_| *transaction.tx_hash());
        let mut pooled = Self::new(transaction.convert(), encoded_length);
        if let Some(hash) = network_hash {
            pooled.frame_network_hash = OnceLock::from(hash);
        }
        pooled
    }

    fn hash(&self) -> &TxHash {
        if self.is_eip8141() {
            self.frame_network_hash
                .get_or_init(|| alloy_primitives::keccak256(self.encoded_2718()))
        } else {
            self.rpc_hash()
        }
    }

    fn rpc_hash(&self) -> &TxHash {
        self.inner.transaction.tx_hash()
    }

    fn sender(&self) -> Address {
        self.inner.transaction.signer()
    }

    fn sender_ref(&self) -> &Address {
        self.inner.transaction.signer_ref()
    }

    fn cost(&self) -> &U256 {
        &self.inner.cost
    }
    fn frame_validation(&self) -> Option<&Arc<reth_transaction_pool::validate::FrameValidation>> {
        self.inner.frame_validation.as_ref()
    }
    fn set_frame_validation(
        &mut self,
        metadata: Arc<reth_transaction_pool::validate::FrameValidation>,
    ) -> Result<(), &'static str> {
        if !self.is_eip8141()
            || metadata.sender != self.sender()
            || metadata.sender_nonce != self.nonce()
        {
            return Err("frame validation metadata sender or nonce mismatch");
        }
        self.inner.cost = metadata.max_cost;
        self.inner.frame_validation = Some(metadata);
        Ok(())
    }

    fn encoded_length(&self) -> usize {
        self.inner.encoded_length
    }
}

impl<Cons: Typed2718, Pooled> Typed2718 for DogeosPooledTransaction<Cons, Pooled> {
    fn ty(&self) -> u8 {
        self.inner.ty()
    }
}

impl<Cons: InMemorySize, Pooled> InMemorySize for DogeosPooledTransaction<Cons, Pooled> {
    fn size(&self) -> usize {
        self.inner.size()
    }
}

impl<Cons, Pooled> Transaction for DogeosPooledTransaction<Cons, Pooled>
where
    Cons: Transaction,
    Pooled: core::fmt::Debug + Send + Sync + 'static,
{
    fn frame_transaction(&self) -> Option<&alloy_consensus::TxEip8141> {
        self.inner.frame_transaction()
    }
    fn max_fee_per_gas_u256(&self) -> U256 {
        self.frame_execution_cap
            .unwrap_or_else(|| self.inner.max_fee_per_gas_u256())
    }
    fn max_priority_fee_per_gas_u256(&self) -> Option<U256> {
        self.inner.max_priority_fee_per_gas_u256()
    }
    fn chain_id(&self) -> Option<u64> {
        self.inner.chain_id()
    }
    fn nonce(&self) -> u64 {
        self.inner.nonce()
    }
    fn gas_limit(&self) -> u64 {
        self.inner.gas_limit()
    }
    fn gas_price(&self) -> Option<u128> {
        self.inner.gas_price()
    }
    fn max_fee_per_gas(&self) -> u128 {
        self.max_fee_per_gas_u256().saturating_to()
    }
    fn max_priority_fee_per_gas(&self) -> Option<u128> {
        self.inner.max_priority_fee_per_gas()
    }
    fn max_fee_per_blob_gas(&self) -> Option<u128> {
        self.inner.max_fee_per_blob_gas()
    }
    fn priority_fee_or_price_u256(&self) -> U256 {
        self.max_priority_fee_per_gas_u256()
            .unwrap_or_else(|| U256::from(self.priority_fee_or_price()))
    }
    fn priority_fee_or_price(&self) -> u128 {
        self.inner.priority_fee_or_price()
    }
    fn effective_gas_price(&self, base_fee: Option<u64>) -> u128 {
        self.effective_gas_price_u256(base_fee).saturating_to()
    }
    fn is_dynamic_fee(&self) -> bool {
        self.inner.is_dynamic_fee()
    }
    fn kind(&self) -> TxKind {
        self.inner.kind()
    }
    fn is_create(&self) -> bool {
        self.inner.is_create()
    }
    fn value(&self) -> U256 {
        self.inner.value()
    }
    fn input(&self) -> &Bytes {
        self.inner.input()
    }
    fn access_list(&self) -> Option<&AccessList> {
        self.inner.access_list()
    }
    fn blob_versioned_hashes(&self) -> Option<&[B256]> {
        self.inner.blob_versioned_hashes()
    }
    fn authorization_list(&self) -> Option<&[SignedAuthorization]> {
        self.inner.authorization_list()
    }
}

impl<Cons, Pooled> EthPoolTransaction for DogeosPooledTransaction<Cons, Pooled>
where
    Cons: SignedTransaction + From<Pooled>,
    Pooled: SignedTransaction + TryFrom<Cons, Error: core::error::Error>,
{
    fn validate_eip8141_structure(
        &self,
    ) -> Result<(), alloy_consensus::transaction::TxEip8141ValidationError> {
        self.frame_transaction().map_or(Ok(()), |tx| tx.validate())
    }
    fn take_blob(&mut self) -> EthBlobTransactionSidecar {
        EthBlobTransactionSidecar::None
    }

    fn try_into_pooled_eip4844(
        self,
        _sidecar: Arc<BlobTransactionSidecarVariant>,
    ) -> Option<Recovered<Self::Pooled>> {
        None
    }

    fn try_from_eip4844(
        _transaction: Recovered<Self::Consensus>,
        _sidecar: BlobTransactionSidecarVariant,
    ) -> Option<Self> {
        None
    }

    fn validate_blob(
        &self,
        _sidecar: &BlobTransactionSidecarVariant,
        _settings: &KzgSettings,
    ) -> Result<(), BlobTransactionValidationError> {
        Err(BlobTransactionValidationError::NotBlobTransaction(
            self.ty(),
        ))
    }
}

impl<Cons: ScrollTransaction, Pooled> ScrollTransaction for DogeosPooledTransaction<Cons, Pooled> {
    fn is_l1_message(&self) -> bool {
        self.inner.transaction.is_l1_message()
    }

    fn queue_index(&self) -> Option<u64> {
        self.inner.transaction.queue_index()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_consensus::{Signed, TxLegacy};
    use alloy_primitives::Signature;

    #[test]
    fn pooled_frame_keeps_network_identity_and_orders_by_da_adjusted_tip() {
        use alloy_consensus::TxEip8141;
        use alloy_eips::eip8141::{Frame, TransactionFees};
        use reth_transaction_pool::{CoinbaseTipOrdering, Priority, TransactionOrdering};

        let sender = Address::repeat_byte(1);
        let frame = TxEip8141 {
            sender,
            frames: vec![Frame::default()],
            fees: TransactionFees {
                max_fee: U256::from(1_000_000),
                max_priority_fee_per_gas: U256::from(10),
            },
            ..Default::default()
        };
        let encoded = frame.encoded_2718();
        let rpc_id = frame.signature_hash();
        let network_hash = alloy_primitives::keccak256(&encoded);
        let pooled = ScrollPooledTransaction::from(frame);
        let mut tx: DogeosPooledTransaction =
            PoolTransaction::from_pooled(Recovered::new_unchecked(pooled, sender));
        assert_eq!(*tx.hash(), network_hash);
        assert_eq!(*tx.rpc_hash(), rpc_id);
        assert_eq!(tx.da_bytes().as_ref(), encoded.as_slice());
        tx.set_frame_execution_cap(U256::from(12));
        let ordering = CoinbaseTipOrdering::default();
        assert_eq!(ordering.priority(&tx, 10), Priority::Value(U256::from(2)));
        assert_eq!(ordering.priority(&tx, 13), Priority::None);
        assert_eq!(*tx.cost(), U256::from(1_000_000));
        let consensus = tx.into_consensus();
        assert_eq!(*consensus.tx_hash(), rpc_id);
        assert_eq!(consensus.encoded_2718(), encoded);
    }

    #[test]
    fn caches_canonical_2718_bytes() {
        let transaction: ScrollTransactionSigned = Signed::new_unchecked(
            TxLegacy::default(),
            Signature::test_signature(),
            B256::repeat_byte(1),
        )
        .into();
        let expected: Bytes = transaction.encoded_2718().into();
        let pooled =
            DogeosPooledTransaction::<ScrollTransactionSigned, ScrollPooledTransaction>::new(
                Recovered::new_unchecked(transaction, Address::repeat_byte(2)),
                expected.len(),
            );

        assert_eq!(pooled.hash(), pooled.rpc_hash());
        assert_eq!(pooled.encoded_2718(), &expected);
        assert_eq!(
            pooled.encoded_2718().as_ptr(),
            pooled.encoded_2718().as_ptr()
        );
    }
}
