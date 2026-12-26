//! Host-side policy metering for contract bytecode in a candidate block.
//!
//! Loaded code is deduplicated by hash. Each EIP-7702 authorization additionally reserves 23 bytes
//! for an old delegation marker that pre-execution may overwrite before inspector hooks run. This
//! is a conservative allowance, including duplicate/invalid authorizations, not an exact witness
//! serializer. Reservations accumulate across accepted transactions and roll back with rejection.
//!
//! This inspector deliberately does not change consensus execution. When a policy limit is hit it
//! stops the interpreter with an ordinary halt, and the caller **must discard the entire transaction
//! result** after checking [`CodeWitnessHandle::exceeded`]. It must never commit that synthetic halt.

use alloy_primitives::{Address, B256};
use dogeos_evm2::DogeOSTypes;
use evm2::{
    Inspector,
    interpreter::{InstrStop, Interpreter, Message, MessageKind, MessageResult, op},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};

/// Initial operator policy, not a measured prover-capacity guarantee or a consensus limit.
pub const DEFAULT_MAX_CODE_WITNESS_BYTES: u64 = 32 * 1024 * 1024;

/// The policy that interrupted execution; work exhaustion does not prove code overflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeWitnessLimit {
    /// The union of accepted and pending code exceeds the block code budget.
    CodeBytes,
    /// This transaction exhausted its opcode execution allowance.
    ExecutionSteps,
}

#[derive(Debug)]
struct Meter {
    max_code_bytes: u64,
    max_steps: u64,
    accepted: HashMap<B256, u64>,
    pending: HashMap<B256, u64>,
    accepted_bytes: u64,
    pending_bytes: u64,
    transaction_bytes: u64,
    steps: u64,
    exceeded: Option<CodeWitnessLimit>,
    initialized: bool,
}

impl Meter {
    fn reserve(&mut self, bytes: u64) {
        self.pending_bytes = self.pending_bytes.saturating_add(bytes);
        self.transaction_bytes = self.transaction_bytes.saturating_add(bytes);
        if self.accepted_bytes.saturating_add(self.pending_bytes) > self.max_code_bytes {
            self.exceeded.get_or_insert(CodeWitnessLimit::CodeBytes);
        }
    }

    fn record(&mut self, hash: B256, bytes: usize) {
        if bytes == 0 || self.pending.contains_key(&hash) {
            return;
        }
        let bytes = bytes as u64;
        self.pending.insert(hash, bytes);
        self.transaction_bytes = self.transaction_bytes.saturating_add(bytes);
        if !self.accepted.contains_key(&hash) {
            self.pending_bytes = self.pending_bytes.saturating_add(bytes);
        }
        if self.accepted_bytes.saturating_add(self.pending_bytes) > self.max_code_bytes {
            self.exceeded.get_or_insert(CodeWitnessLimit::CodeBytes);
        }
    }

    fn reset_transaction(&mut self) {
        self.pending.clear();
        self.pending_bytes = 0;
        self.transaction_bytes = 0;
        self.steps = 0;
        self.exceeded = None;
        self.initialized = false;
    }
}

/// Shared transaction checkpoint and block-level code union, independent of database caches.
#[derive(Debug, Clone)]
pub struct CodeWitnessHandle(Arc<Mutex<Meter>>);

impl CodeWitnessHandle {
    /// Creates an empty block meter. Use `u64::MAX` for an effectively unlimited step allowance.
    pub fn new(max_code_bytes: u64, max_steps: u64) -> Self {
        Self(Arc::new(Mutex::new(Meter {
            max_code_bytes,
            max_steps,
            accepted: HashMap::new(),
            pending: HashMap::new(),
            accepted_bytes: 0,
            pending_bytes: 0,
            transaction_bytes: 0,
            steps: 0,
            exceeded: None,
            initialized: false,
        })))
    }

    fn lock(&self) -> MutexGuard<'_, Meter> {
        self.0.lock().expect("code witness meter lock poisoned")
    }

    /// Creates the EVM inspector sharing this handle's transaction and block accounting.
    pub fn inspector(&self) -> CodeWitnessInspector {
        CodeWitnessInspector {
            handle: self.clone(),
            pending_access: None,
            recovered_signer: None,
        }
    }

    /// Starts a candidate transaction, preserving only previously accepted code.
    pub fn begin_transaction(&self) {
        self.lock().reset_transaction();
    }

    /// Accepts the pending union. Returns false if execution exceeded a policy limit.
    pub fn accept_transaction(&self) -> bool {
        let mut meter = self.lock();
        if meter.exceeded.is_some() {
            return false;
        }
        let pending = std::mem::take(&mut meter.pending);
        meter.accepted.extend(pending);
        meter.accepted_bytes = meter.accepted_bytes.saturating_add(meter.pending_bytes);
        meter.pending_bytes = 0;
        true
    }

    /// Drops candidate accounting. Database cache contents do not affect the next transaction.
    pub fn reject_transaction(&self) {
        self.lock().reset_transaction();
    }

    /// Returns the reason execution must be discarded, if any.
    pub fn exceeded(&self) -> Option<CodeWitnessLimit> {
        self.lock().exceeded
    }
    /// Returns this transaction's distinct code bytes plus its conservative authorization reserve.
    pub fn transaction_code_bytes(&self) -> u64 {
        self.lock().transaction_bytes
    }
    /// Returns accepted code union bytes plus accumulated authorization reserves.
    pub fn block_code_bytes(&self) -> u64 {
        self.lock().accepted_bytes
    }
    /// Returns accepted plus newly accessed candidate code bytes.
    pub fn candidate_code_bytes(&self) -> u64 {
        let meter = self.lock();
        meter.accepted_bytes.saturating_add(meter.pending_bytes)
    }
    /// Returns opcodes executed in this transaction.
    pub fn steps(&self) -> u64 {
        self.lock().steps
    }
}

/// Observes already-loaded transaction code without additional database reads.
/// Successful opcodes do not scan the transaction account set.
#[derive(Debug, Clone)]
pub struct CodeWitnessInspector {
    handle: CodeWitnessHandle,
    pending_access: Option<Address>,
    recovered_signer: Option<Address>,
}

impl CodeWitnessInspector {
    fn initial_codes(&self, host: &mut evm2::Evm<'_, DogeOSTypes>) {
        let mut meter = self.handle.lock();
        if meter.initialized {
            return;
        }
        meter.initialized = true;
        // Validation may overwrite delegation markers before the first frame hook.
        meter.reserve((host.tx_env().ext.authorization_list_len as u64).saturating_mul(23));
        // Inspect only this transaction's loaded accounts once. Accepted cache entries do not count.
        let addresses = host
            .state()
            .loaded_accounts()
            .map(|(address, _)| *address)
            .collect::<Vec<_>>();
        for address in addresses {
            // Every address came from the overlay, so this never loads an additional account.
            if let Ok(Some(account)) = host.state_mut().account_info_untracked(&address)
                && let Some(code) = account
                    .code
                    .as_ref()
                    .or_else(|| host.overlay_db().cache.contracts.get(&account.code_hash))
            {
                meter.record(account.code_hash, code.original_byte_slice().len());
            }
        }
    }

    fn account_code(&self, host: &mut evm2::Evm<'_, DogeOSTypes>, address: Address) {
        // The opcode/message producer already loaded the account and its runtime. Native account
        // information keeps code separate, so consult the loaded code cache without a DB read.
        let Ok(Some(account)) = host.state_mut().account_info_untracked(&address) else {
            return;
        };
        let Some(code) = account
            .code
            .as_ref()
            .or_else(|| host.overlay_db().cache.contracts.get(&account.code_hash))
        else {
            return;
        };
        let mut meter = self.handle.lock();
        meter.record(account.code_hash, code.original_byte_slice().len());
    }
    fn stop_if_exceeded(&self, interp: &mut Interpreter<'_, '_, DogeOSTypes>) {
        if self.handle.exceeded().is_some() {
            interp.set_stop(InstrStop::OutOfGas);
        }
    }
}

impl Inspector<DogeOSTypes> for CodeWitnessInspector {
    fn frame_start(
        &mut self,
        _: usize,
        frame: &alloy_eips::eip8141::Frame,
        host: &mut evm2::Evm<'_, DogeOSTypes>,
    ) {
        use alloy_eips::eip8141::{FrameMode, SET_DELEGATE_SELECTOR, SET_KEY_SELECTOR};

        // Native default-account migration can queue a marker without executing
        // SETSELFDELEGATE. As with that opcode, reserve even if the action later reverts.
        // EIP-8141 sets ORIGIN to the sender before entering a Sender frame.
        let sender = host.tx_env().origin;
        if frame.mode == FrameMode::Sender
            && frame.resolved_target(sender) == sender
            && (frame.data.starts_with(&SET_DELEGATE_SELECTOR)
                || frame.data.starts_with(&SET_KEY_SELECTOR))
        {
            self.handle.lock().reserve(23);
        }
    }

    fn initialize_interp(&mut self, interp: &mut Interpreter<'_, '_, DogeOSTypes>) {
        self.initial_codes(interp.host());
        // CREATE initcode comes from calldata, while CALL bytecode is a witness dependency.
        if !matches!(
            interp.message().kind,
            MessageKind::Create | MessageKind::Create2
        ) {
            self.handle.lock().record(
                interp.original_bytecode_hash(),
                interp.original_bytecode_slice().len(),
            );
        }
        self.stop_if_exceeded(interp);
    }
    fn step(&mut self, interp: &mut Interpreter<'_, '_, DogeOSTypes>) {
        let mut meter = self.handle.lock();
        if meter.steps >= meter.max_steps {
            meter
                .exceeded
                .get_or_insert(CodeWitnessLimit::ExecutionSteps);
        }
        if meter.exceeded.is_some() {
            interp.set_stop(InstrStop::OutOfGas);
            return;
        }
        meter.steps = meter.steps.saturating_add(1);
        if interp.opcode() == op::SETSELFDELEGATE
            && interp.host().feature(evm2::EvmFeatures::EIP7851)
        {
            // The marker is applied after execution, so reserve it before the write. This is
            // conservative for failed, repeated or reverted operations, like EIP-7702 above.
            meter.reserve(23);
        }
        self.pending_access = match interp.opcode() {
            op::EXTCODESIZE | op::EXTCODECOPY => interp
                .stack()
                .peek(0)
                .map(|v| Address::from_word(B256::from(v))),
            _ => None,
        };
    }
    fn step_end(&mut self, interp: &mut Interpreter<'_, '_, DogeOSTypes>) {
        if let Some(address) = self.pending_access.take() {
            // Failed opcodes can stop before loading the account. Only the uncommon failure
            // path scans loaded addresses; successful EXTCODE instructions already loaded it.
            if interp.result().is_ok()
                || interp
                    .host()
                    .state()
                    .loaded_accounts()
                    .any(|(loaded, _)| *loaded == address)
            {
                self.account_code(interp.host(), address);
            }
        }
        self.stop_if_exceeded(interp);
    }
    fn call(
        &mut self,
        interp: &mut Interpreter<'_, '_, DogeOSTypes>,
        message: &mut Message<DogeOSTypes>,
    ) -> Option<MessageResult<DogeOSTypes>> {
        self.initial_codes(interp.host());
        self.handle.lock().record(
            message.code.hash_slow(),
            message.code.original_byte_slice().len(),
        );
        // A different code address proves that the producer resolved a delegation marker.
        if message.call_target != message.code_address {
            self.account_code(interp.host(), message.call_target);
        }
        None
    }
    fn ecrecover(&mut self, address: Address, _: B256, _: bool) {
        self.recovered_signer = Some(address);
    }
    fn call_end(
        &mut self,
        interp: &mut Interpreter<'_, '_, DogeOSTypes>,
        message: &Message<DogeOSTypes>,
        _: &mut MessageResult<DogeOSTypes>,
    ) {
        if let Some(address) = self.recovered_signer.take() {
            // EIP-8151 has already loaded the recovered account's code, even if the
            // signature is rejected. Observe it before the caller can revert or replace it.
            self.account_code(interp.host(), address);
        }
        self.handle.lock().record(
            message.code.hash_slow(),
            message.code.original_byte_slice().len(),
        );
    }
    fn create(
        &mut self,
        interp: &mut Interpreter<'_, '_, DogeOSTypes>,
        _: &mut Message<DogeOSTypes>,
    ) -> Option<MessageResult<DogeOSTypes>> {
        self.initial_codes(interp.host());
        None
    }
    fn create_end(
        &mut self,
        interp: &mut Interpreter<'_, '_, DogeOSTypes>,
        message: &Message<DogeOSTypes>,
        result: &mut MessageResult<DogeOSTypes>,
    ) {
        if result.stop.is_success() {
            self.account_code(interp.host(), message.destination);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ScrollEvmFactory,
        test_utils::{env, transaction},
    };
    use alloy_consensus::{TxEip7702, TxLegacy, transaction::Recovered};
    use alloy_eips::eip7702::{Authorization, SignedAuthorization};
    use alloy_primitives::{Bytes, TxKind, U256};
    use dogeos_evm2::{DogeOSSpecId, DogeOSTransaction, L1FeeInputs, SystemTx};
    use evm2::{
        AccountInfo, TxResult, bytecode::Bytecode, ethereum::LazyTxEip7702, evm::InMemoryDB,
    };
    use reth_evm::Evm;

    fn address(last: u8) -> Address {
        Address::with_last_byte(last)
    }

    fn insert(db: &mut InMemoryDB, address: Address, bytes: Vec<u8>) {
        let code = Bytecode::new_raw(bytes.into());
        db.insert_account_info(
            &address,
            AccountInfo::new(U256::ZERO, 1, code.hash_slow(), Some(code)),
        );
    }

    fn extcode(address: Address, opcode: u8) -> Vec<u8> {
        let mut bytes = Vec::new();
        if opcode == op::EXTCODECOPY {
            // Zero length must still charge the entire loaded code.
            bytes.extend([op::PUSH0, op::PUSH0, op::PUSH0]);
        }
        bytes.push(op::PUSH20);
        bytes.extend_from_slice(address.as_slice());
        bytes.push(opcode);
        if opcode != op::EXTCODECOPY {
            bytes.push(op::POP);
        }
        bytes
    }

    fn run(
        db: &mut InMemoryDB,
        handle: &CodeWitnessHandle,
        target: Address,
    ) -> TxResult<DogeOSTypes> {
        handle.begin_transaction();
        let mut evm = ScrollEvmFactory.create_evm_with_inspector(
            db,
            env(DogeOSSpecId::TSUKI),
            handle.inspector(),
        );
        evm.transact(&transaction(
            TxLegacy {
                to: TxKind::Call(target),
                gas_limit: 1_000_000,
                ..Default::default()
            },
            address(0xf0),
        ))
        .unwrap()
        .result
    }

    #[test]
    fn native_delegation_reserves_a_marker_without_an_opcode() {
        use alloy_consensus::TxEip8141;
        use alloy_eips::eip8141::{
            Frame, FrameLimits, FrameMode, FrameStatus, SECP256K1_VERIFIER, SET_DELEGATE_SELECTOR,
            TransactionFees,
        };

        let key = k256::ecdsa::SigningKey::from_slice(&[7; 32]).unwrap();
        let sender =
            Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
        let proof = [
            &[32, 32][..],
            sender.into_word().as_slice(),
            &[0; 32],
            &[0; 65],
        ]
        .concat();
        let limits = FrameLimits {
            execution: 50_000,
            state: 0,
        };
        let mut tx = TxEip8141 {
            chain_id: 1,
            sender,
            frames: vec![
                Frame {
                    mode: FrameMode::Proof,
                    target: SECP256K1_VERIFIER.into(),
                    limits,
                    data: proof.into(),
                    ..Default::default()
                },
                Frame {
                    mode: FrameMode::Verify,
                    target: sender.into(),
                    flags: 3,
                    limits,
                    ..Default::default()
                },
                Frame {
                    mode: FrameMode::Sender,
                    data: [&SET_DELEGATE_SELECTOR[..], address(0x80).as_slice()]
                        .concat()
                        .into(),
                    limits: FrameLimits {
                        state: 50_000,
                        ..limits
                    },
                    ..Default::default()
                },
            ],
            fees: TransactionFees {
                max_fee: U256::from(1_000_000),
                max_priority_fee_per_gas: U256::ONE,
            },
            ..Default::default()
        };
        let (signature, recovery) = key.sign_prehash_recoverable(tx.signature_hash().as_slice());
        let mut data = tx.frames[0].data.to_vec();
        data[66] = recovery.to_byte();
        data[67..].copy_from_slice(signature.to_bytes().as_slice());
        tx.frames[0].data = data.into();
        let request = Recovered::new_unchecked(
            DogeOSTransaction {
                envelope: tx.into(),
                l1_fee: L1FeeInputs {
                    rlp_bytes: Some(Bytes::new()),
                    compression_ratio: Some(crate::TX_L1_FEE_PRECISION_U256),
                    compressed_size: Some(0),
                },
            },
            sender,
        );
        let mut db = InMemoryDB::default();
        db.insert_account_info(
            &sender,
            AccountInfo::default().with_balance(U256::from(10_000_000)),
        );
        // The three-byte prefix and 20-byte address exceed a 22-byte block budget.
        let meter = CodeWitnessHandle::new(22, u64::MAX);
        meter.begin_transaction();
        let mut evm = ScrollEvmFactory.create_evm_with_inspector(
            db,
            env(DogeOSSpecId::KASEI),
            meter.inspector(),
        );
        let result = evm.transact(&request).unwrap().result;
        assert_eq!(
            result.frame.unwrap().receipts[2].status,
            FrameStatus::Success
        );
        assert_eq!(meter.transaction_code_bytes(), 23);
        assert_eq!(meter.exceeded(), Some(CodeWitnessLimit::CodeBytes));
        assert!(!meter.accept_transaction());
    }

    #[test]
    fn kasei_ecrecover_rejects_contract_signers_and_meters_their_code() {
        let key = k256::ecdsa::SigningKey::from_slice(&[0x11; 32]).unwrap();
        let recovered =
            Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
        let digest = [0x42; 32];
        let (signature, recovery_id) = key.sign_prehash_recoverable(&digest);
        let mut input = vec![0; 128];
        input[..32].copy_from_slice(&digest);
        input[63] = 27 + recovery_id.to_byte();
        input[64..].copy_from_slice(&signature.to_bytes());
        for spec in [DogeOSSpecId::TSUKI_V2, DogeOSSpecId::KASEI] {
            let mut db = InMemoryDB::default();
            insert(&mut db, recovered, vec![op::STOP; 1024]);
            let meter = CodeWitnessHandle::new(1023, u64::MAX);
            meter.begin_transaction();
            let mut evm =
                ScrollEvmFactory.create_evm_with_inspector(&mut db, env(spec), meter.inspector());
            let result = evm
                .transact(&transaction(
                    TxLegacy {
                        to: address(1).into(),
                        gas_limit: 100_000,
                        input: input.clone().into(),
                        ..Default::default()
                    },
                    address(0xa0),
                ))
                .unwrap()
                .result;
            assert!(result.is_success());
            if spec == DogeOSSpecId::KASEI {
                assert!(result.output.is_empty());
                assert_eq!(meter.transaction_code_bytes(), 1024);
                assert_eq!(meter.exceeded(), Some(CodeWitnessLimit::CodeBytes));
            } else {
                assert_eq!(result.output.as_ref(), recovered.into_word().as_slice());
                assert_eq!(meter.exceeded(), None);
            }
        }
    }

    #[test]
    fn code_witness_extcode_size_copy_hash_and_revert() {
        for op in [op::EXTCODESIZE, op::EXTCODECOPY, op::EXTCODEHASH] {
            let mut db = InMemoryDB::default();
            let target = address(0x80);
            let entry = address(0x81);
            insert(&mut db, target, vec![op::STOP; 1000]);
            let mut code = extcode(target, op);
            code.extend(extcode(target, op));
            code.extend([op::PUSH0, op::PUSH0, op::REVERT]);
            let expected = code.len() as u64 + if op == op::EXTCODEHASH { 0 } else { 1000 };
            insert(&mut db, entry, code);
            let handle = CodeWitnessHandle::new(10_000, u64::MAX);
            assert_eq!(run(&mut db, &handle, entry).stop, InstrStop::Revert);
            assert_eq!(handle.transaction_code_bytes(), expected);
            assert_eq!(handle.exceeded(), None);
            assert!(handle.accept_transaction());
            assert_eq!(handle.block_code_bytes(), expected);
        }
    }

    #[test]
    fn code_witness_cache_hits_and_rejected_candidates_do_not_bypass_union() {
        let mut db = InMemoryDB::default();
        let target = address(0x80);
        let entry = address(0x81);
        insert(&mut db, target, vec![op::STOP; 1000]);
        let code = extcode(target, op::EXTCODESIZE);
        let size = code.len() as u64 + 1000;
        insert(&mut db, entry, code);
        let handle = CodeWitnessHandle::new(size - 1, u64::MAX);
        for _ in 0..2 {
            drop(run(&mut db, &handle, entry));
            assert_eq!(handle.exceeded(), Some(CodeWitnessLimit::CodeBytes));
            assert_eq!(handle.transaction_code_bytes(), size);
            assert!(!handle.accept_transaction());
            handle.reject_transaction();
            assert_eq!(handle.block_code_bytes(), 0);
        }
        let handle = CodeWitnessHandle::new(size, u64::MAX);
        for _ in 0..2 {
            drop(run(&mut db, &handle, entry));
            assert_eq!(handle.exceeded(), None);
            assert_eq!(handle.transaction_code_bytes(), size);
            assert!(handle.accept_transaction());
            assert_eq!(handle.block_code_bytes(), size);
        }
    }

    #[test]
    fn code_witness_split_transactions_and_step_exhaustion() {
        let mut db = InMemoryDB::default();
        insert(&mut db, address(0x80), vec![op::STOP; 100]);
        insert(&mut db, address(0x81), vec![op::STOP; 101]);
        let handle = CodeWitnessHandle::new(150, u64::MAX);
        drop(run(&mut db, &handle, address(0x80)));
        assert!(handle.accept_transaction());
        drop(run(&mut db, &handle, address(0x81)));
        assert_eq!(handle.exceeded(), Some(CodeWitnessLimit::CodeBytes));
        assert_eq!(handle.transaction_code_bytes(), 101);
        assert_eq!(handle.candidate_code_bytes(), 201);
        handle.reject_transaction();
        assert_eq!(handle.block_code_bytes(), 100);

        // Infinite loop is interrupted at the work allowance, independently of code size.
        insert(
            &mut db,
            address(0x82),
            vec![op::JUMPDEST, op::PUSH0, op::JUMP],
        );
        let handle = CodeWitnessHandle::new(1000, 7);
        drop(run(&mut db, &handle, address(0x82)));
        assert_eq!(handle.exceeded(), Some(CodeWitnessLimit::ExecutionSteps));
        assert_eq!(handle.steps(), 7);
        assert_eq!(handle.transaction_code_bytes(), 3);
    }

    #[test]
    fn code_witness_delegated_call_counts_marker_and_target() {
        let mut db = InMemoryDB::default();
        let delegation = Bytecode::new_eip7702(address(0x80));
        insert(&mut db, address(0x80), vec![op::STOP; 100]);
        db.insert_account_info(
            &address(0x81),
            AccountInfo::new(U256::ZERO, 1, delegation.hash_slow(), Some(delegation)),
        );
        let handle = CodeWitnessHandle::new(1000, u64::MAX);
        drop(run(&mut db, &handle, address(0x81)));
        assert_eq!(handle.exceeded(), None);
        assert_eq!(handle.transaction_code_bytes(), 123);
    }

    #[test]
    fn code_witness_replaced_authorization_markers_have_transactional_reserve() {
        let mut db = InMemoryDB::default();
        let old_marker = Bytecode::new_eip7702(address(0x83));
        db.insert_account_info(
            &address(0x81),
            AccountInfo::new(U256::ZERO, 1, old_marker.hash_slow(), Some(old_marker)),
        );
        insert(&mut db, address(0x80), vec![op::STOP; 100]);
        let auth = SignedAuthorization::new_unchecked(
            Authorization {
                chain_id: U256::ZERO,
                address: address(0x80),
                nonce: 1,
            },
            0,
            U256::ONE,
            U256::ONE,
        );
        let tx = DogeOSTransaction::from_recovered(
            Recovered::new_unchecked(
                LazyTxEip7702::from_cached_recovered_authorizations(
                    TxEip7702 {
                        chain_id: 1,
                        to: address(0x81),
                        gas_limit: 1_000_000,
                        authorization_list: vec![auth],
                        ..Default::default()
                    },
                    vec![Some(address(0x81))],
                ),
                address(0xf0),
            ),
            L1FeeInputs {
                rlp_bytes: Some(Bytes::new()),
                compression_ratio: Some(crate::TX_L1_FEE_PRECISION_U256),
                compressed_size: Some(0),
            },
        );
        let mut simulate = |handle: &CodeWitnessHandle| {
            handle.begin_transaction();
            let mut evm = ScrollEvmFactory.create_evm_with_inspector(
                &mut db,
                env(DogeOSSpecId::TSUKI),
                handle.inspector(),
            );
            evm.transact(&tx).unwrap()
        };

        // 100 runtime + 23 new marker + 23 old-marker allowance, even though the old code is
        // already overwritten before the first call hook. The state result proves replacement.
        let handle = CodeWitnessHandle::new(146, u64::MAX);
        let output = simulate(&handle);
        assert!(output.result.is_success());
        assert_eq!(
            output
                .pending_state
                .account_info(&address(0x81))
                .unwrap()
                .code
                .as_ref()
                .unwrap()
                .eip7702_address(),
            Some(address(0x80))
        );
        assert_eq!(handle.transaction_code_bytes(), 146);
        assert!(handle.accept_transaction());
        assert_eq!(handle.block_code_bytes(), 146);
        simulate(&handle);
        assert_eq!(handle.exceeded(), Some(CodeWitnessLimit::CodeBytes));
        assert_eq!(handle.candidate_code_bytes(), 169);
        handle.reject_transaction();
        assert_eq!(handle.block_code_bytes(), 146);
        assert_eq!(handle.candidate_code_bytes(), 146);

        let handle = CodeWitnessHandle::new(145, u64::MAX);
        simulate(&handle);
        assert_eq!(handle.exceeded(), Some(CodeWitnessLimit::CodeBytes));
        assert!(!handle.accept_transaction());
        handle.reject_transaction();
        assert_eq!(handle.candidate_code_bytes(), 0);
    }

    #[test]
    fn code_witness_nested_revert_and_early_call_abort() {
        let mut db = InMemoryDB::default();
        let mut child = extcode(address(0x80), op::EXTCODECOPY);
        child.extend([op::PUSH0, op::PUSH0, op::REVERT]);
        let child_len = child.len() as u64;
        insert(&mut db, address(0x80), vec![op::STOP; 1000]);
        insert(&mut db, address(0x81), child);
        let mut parent = vec![op::PUSH0; 5];
        parent.push(op::PUSH20);
        parent.extend_from_slice(address(0x81).as_slice());
        parent.extend([op::PUSH3, 0x01, 0x00, 0x00, op::CALL, op::POP, op::STOP]);
        let parent_len = parent.len() as u64;
        insert(&mut db, address(0x82), parent);

        let handle = CodeWitnessHandle::new(10_000, u64::MAX);
        assert!(run(&mut db, &handle, address(0x82)).is_success());
        assert_eq!(
            handle.transaction_code_bytes(),
            parent_len + child_len + 1000
        );

        // The CALL opcode has queued a frame when its code loads exceed the limit. Replacing
        // that action must safely halt before executing the child rather than panic or bypass it.
        let handle = CodeWitnessHandle::new(parent_len, u64::MAX);
        drop(run(&mut db, &handle, address(0x82)));
        assert_eq!(handle.exceeded(), Some(CodeWitnessLimit::CodeBytes));
        assert_eq!(handle.transaction_code_bytes(), parent_len + child_len);
    }

    #[test]
    fn code_witness_does_not_add_reads_for_failed_internal_calls() {
        let target = address(0x80);
        let entry = address(0x81);
        let mut db = InMemoryDB::default();
        insert(&mut db, target, vec![op::STOP; 1000]);
        // CALL with value one from a zero-balance contract fails before entering the child.
        let mut code = vec![op::PUSH0; 4];
        code.extend([op::PUSH1, 1, op::PUSH20]);
        code.extend_from_slice(target.as_slice());
        code.extend([op::PUSH2, 0xff, 0xff, op::CALL, op::POP, op::STOP]);
        insert(&mut db, entry, code);
        let tx = transaction(
            TxLegacy {
                to: TxKind::Call(entry),
                gas_limit: 1_000_000,
                ..Default::default()
            },
            address(0xf0),
        );
        let mut plain = ScrollEvmFactory.create_evm(db.clone(), env(DogeOSSpecId::TSUKI));
        assert!(plain.transact_result(&tx).unwrap().is_success());
        let expected = plain.take_state_cache();
        let expected_bytes = expected
            .contracts
            .values()
            .map(|code| code.original_byte_slice().len() as u64)
            .sum::<u64>();
        let handle = CodeWitnessHandle::new(10_000, u64::MAX);
        handle.begin_transaction();
        let mut traced = ScrollEvmFactory.create_evm_with_inspector(
            db,
            env(DogeOSSpecId::TSUKI),
            handle.inspector(),
        );
        assert!(traced.transact_result(&tx).unwrap().is_success());
        assert_eq!(traced.take_state_cache(), expected);
        assert_eq!(handle.transaction_code_bytes(), expected_bytes);
    }

    #[test]
    fn code_witness_created_runtime_and_system_calls() {
        let mut db = InMemoryDB::default();
        let handle = CodeWitnessHandle::new(1000, u64::MAX);
        handle.begin_transaction();
        let mut evm = ScrollEvmFactory.create_evm_with_inspector(
            &mut db,
            env(DogeOSSpecId::TSUKI),
            handle.inspector(),
        );
        // Initcode is transaction data; only the 100-byte deployed runtime counts as witness code.
        let tx = transaction(
            TxLegacy {
                to: TxKind::Create,
                gas_limit: 1_000_000,
                input: Bytes::from(vec![op::PUSH1, 100, op::PUSH0, op::RETURN]),
                ..Default::default()
            },
            address(0xf0),
        );
        assert!(evm.transact(&tx).unwrap().result.is_success());
        assert_eq!(handle.transaction_code_bytes(), 100);
        assert!(handle.accept_transaction());
        drop(evm);

        insert(&mut db, address(0x80), vec![op::STOP; 101]);
        handle.begin_transaction();
        let mut evm = ScrollEvmFactory.create_evm(&mut db, env(DogeOSSpecId::TSUKI));
        evm.set_inspector(handle.inspector());
        assert!(
            evm.inner_mut()
                .system_call(SystemTx::new(address(0x80), Bytes::new()).with_caller(address(0xff)))
                .unwrap()
                .discard()
                .is_success()
        );
        assert_eq!(handle.transaction_code_bytes(), 101);
        assert!(handle.accept_transaction());
        assert_eq!(handle.block_code_bytes(), 201);
    }
}
