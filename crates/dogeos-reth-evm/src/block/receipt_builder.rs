use alloy_primitives::U256;
use core::fmt::Debug;
use dogeos_evm2::DogeOSTypes;
use evm2::TxResult;

/// Context for building a receipt.
#[derive(Debug)]
pub struct ReceiptBuilderCtx {
    /// Transaction type byte.
    pub tx_type: u8,
    /// Result of transaction execution.
    pub result: TxResult<DogeOSTypes>,
    /// Cumulative gas used.
    pub cumulative_gas_used: u64,
    /// L1 fee.
    pub l1_fee: U256,
}

/// Type that knows how to build a receipt based on execution result.
#[auto_impl::auto_impl(&, Arc)]
pub trait ScrollReceiptBuilder: Debug {
    /// Transaction type.
    type Transaction;
    /// Receipt type.
    type Receipt;

    /// Builds a receipt given a transaction type and the result of the execution.
    fn build_receipt(&self, ctx: ReceiptBuilderCtx) -> Self::Receipt;
}
