//! Fast `Value` slot accesses on x86-64.
//!
//! A slot is sixteen bytes that threads read and write as one unit. The only
//! instruction that does so on every x86-64 CPU is `lock cmpxchg16b`, which
//! owns the cache line even to read it. On a CPU with AVX an aligned `movdqa`
//! is atomic too. The target CPU is not known at compile time, so each access
//! tests what the runtime found out at startup.

use bex2_abi::OS_WORKER_ATOMIC_MOVES_OFFSET;
use cranelift_codegen::{
    cursor::{Cursor, FuncCursor},
    ir::{
        Endianness, Function, Inst, InstBuilder, InstructionData, MemFlagsData, Opcode, Value,
        types,
    },
    isa::TargetIsa,
};
use target_lexicon::Architecture;

/// Whether `isa` lowers a relaxed 128-bit atomic to a locked instruction that
/// a CPU with AVX does not need.
pub(crate) fn needs_branches(isa: &dyn TargetIsa) -> bool {
    matches!(isa.triple().architecture, Architecture::X86_64)
        && !isa
            .isa_flags()
            .iter()
            .any(|flag| flag.name == "has_avx" && flag.as_bool() == Some(true))
}

/// Rewrites each relaxed 128-bit atomic load and store of `func`, which runs
/// with the worker in the pinned register, to
/// `if worker.atomic_moves { movdqa } else { lock cmpxchg16b }`.
pub(crate) fn branch_on_atomic_moves(func: &mut Function) {
    let accesses: Vec<(Inst, Access)> = func
        .layout
        .blocks()
        .flat_map(|block| func.layout.block_insts(block))
        .filter_map(|inst| Some((inst, slot_access(func, inst)?)))
        .collect();
    for (inst, access) in accesses {
        branch(func, inst, access);
    }
}

#[derive(Clone, Copy)]
enum Access {
    Load { addr: Value },
    Store { addr: Value, value: Value },
}

fn slot_access(func: &Function, inst: Inst) -> Option<Access> {
    let relaxed = |flags| func.dfg.mem_flags[flags].relaxed();
    match func.dfg.insts[inst] {
        InstructionData::LoadNoOffset {
            opcode: Opcode::AtomicLoad,
            flags,
            arg,
        } if relaxed(flags) && func.dfg.value_type(func.dfg.first_result(inst)) == types::I128 => {
            Some(Access::Load { addr: arg })
        }
        InstructionData::StoreNoOffset {
            opcode: Opcode::AtomicStore,
            flags,
            args: [value, addr],
        } if relaxed(flags) && func.dfg.value_type(value) == types::I128 => {
            Some(Access::Store { addr, value })
        }
        _ => None,
    }
}

fn branch(func: &mut Function, inst: Inst, access: Access) {
    let locked_flags = MemFlagsData::trusted().with_relaxed(true);
    let bits = MemFlagsData::new().with_endianness(Endianness::Little);
    let srcloc = func.srcloc(inst);
    let block = func.layout.inst_block(inst).expect("inst in the layout");
    let next = func.layout.next_inst(inst).expect("a block terminator");

    let [fast, locked, done] = std::array::from_fn(|_| func.dfg.make_block());
    func.layout.split_block(done, next);
    func.layout.remove_inst(inst);
    func.layout.insert_block_after(fast, block);
    func.layout.insert_block_after(locked, fast);
    func.layout.set_cold(locked);
    if let Access::Load { .. } = access {
        let loaded = func.dfg.first_result(inst);
        func.dfg.detach_inst_results(inst);
        let words = func.dfg.append_block_param(done, types::I128);
        func.dfg.change_to_alias(loaded, words);
    }

    let mut pos = FuncCursor::new(func).with_srcloc(srcloc);
    pos.goto_bottom(block);
    let worker = pos.ins().get_pinned_reg(types::I64);
    let flag_offset = i32::try_from(OS_WORKER_ATOMIC_MOVES_OFFSET).expect("a small offset");
    let atomic_moves = (pos.ins()).load(types::I32, MemFlagsData::trusted(), worker, flag_offset);
    pos.ins().brif(atomic_moves, fast, &[], locked, &[]);

    // The flag `relaxed` selects `movdqa` over the unaligned `movdqu`.
    pos.goto_bottom(fast);
    match access {
        Access::Load { addr } => {
            let xmm = pos.ins().load(types::I8X16, locked_flags, addr, 0);
            let words = pos.ins().bitcast(types::I128, bits, xmm);
            pos.ins().jump(done, &[words.into()]);
        }
        Access::Store { addr, value } => {
            let xmm = pos.ins().bitcast(types::I8X16, bits, value);
            pos.ins().store(locked_flags, xmm, addr, 0);
            pos.ins().jump(done, &[]);
        }
    }

    pos.goto_bottom(locked);
    match access {
        Access::Load { addr } => {
            let words = pos.ins().atomic_load(types::I128, locked_flags, addr);
            pos.ins().jump(done, &[words.into()]);
        }
        Access::Store { addr, value } => {
            pos.ins().atomic_store(locked_flags, value, addr);
            pos.ins().jump(done, &[]);
        }
    }
}
