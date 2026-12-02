//! MIR -> Cranelift CLIF lowering for a single [`CompiledFuncSpec`].
//!
//! ## Value Representation & GC Safety
//! Every MIR `Local` is a Cranelift `Variable` of type `types::I128` (16-byte
//! `baml_runtime_abi::Value`: low 64 bits = `header`, high 64 bits = `payload`)
//! marked with `declare_var_needs_stack_map`. Every intermediate `I128` value
//! is also registered for stack-map tracking, and a pre-`finalize()` SSA
//! alias-resolution pass guarantees no resolved `I128` value escapes tracking
//! across any call safepoint.
//!
//! For closures, the incoming `closure_ptr` (`I64`) is stored in a
//! `declare_var_needs_stack_map` `I64` variable so Cheney GC relocates the
//! `ClosureObject*` via `forward_word` (`STACK_MAP_VALUE == 0`) across calls.

use baml_bcu::{
    FuncId, LocalTypeDecl, TypeDefId,
    mir::{
        AggregateKind, BinOp, BlockId, CellId, Constant, IndexKind, Local, MirFunctionBody,
        MirFunctionKind, Operand, OperandKind, Place, RuntimeTy, Rvalue, StatementKind, SwitchKey,
        Terminator, TyTemplate, TypeTest, UnaryOp,
    },
};
use baml_mir_linker::LinkedMirProgram;
use baml_runtime_abi::{
    layout::{
        ARRAY_LEN_OFFSET, BOUND_METHOD_FN_PTR_OFFSET, BOUND_METHOD_RECEIVER_OFFSET,
        BYTES_LEN_OFFSET, CELL_VALUE_OFFSET, CLASS_GENERIC_COUNT_OFFSET, CLASS_HEADER_OFFSET,
        CLOSURE_CAPTURES_OFFSET, CLOSURE_FN_PTR_OFFSET, ENUM_VARIANT_DISCRIMINANT_OFFSET,
        INSTANCE_CLASS_OFFSET, INSTANCE_SLOTS_OFFSET, MAP_LEN_OFFSET, MUTATOR_ALLOC_LIMIT_OFFSET,
        MUTATOR_ALLOC_PTR_OFFSET, MUTATOR_GLOBALS_PTR_OFFSET, MUTATOR_HAS_EXCEPTION_OFFSET,
        MUTATOR_THROWN_CONTEXT_OFFSET, MUTATOR_THROWN_VALUE_OFFSET, RAW_FUNCTION_FN_PTR_OFFSET,
        STRING_BYTE_LEN_OFFSET, STRING_DATA_OFFSET, STRING_SLICE_BYTE_LEN_OFFSET, TUPLE_LEN_OFFSET,
        TUPLE_SLOTS_OFFSET, VALUE_HEADER_OFFSET, VALUE_PAYLOAD_OFFSET,
    },
    object::InstanceObject,
    value::{
        HEADER_PAYLOAD_MASK, HEADER_PAYLOAD_SHIFT, ObjectHeader, PANIC_BIT, TYPE_ID_MASK,
        VALUE_SIZE, tag,
    },
};
use baml_type::typetag;
use cranelift_codegen::{
    ir::{
        self, InstBuilder, MemFlagsData, StackSlotData, StackSlotKind,
        condcodes::{FloatCC, IntCC},
        types,
    },
    isa::TargetFrontendConfig,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_module::{DataId, FuncId as ClFuncId};
use rustc_hash::FxHashMap;

use crate::{
    RuntimeProfile, UnsupportedMir,
    reach::{
        CallValAbi, CompiledFuncKey, CompiledFuncSpec, RUNTIME_PANIC_DIV_BY_ZERO,
        RUNTIME_PANIC_NEG_SHIFT, RUNTIME_PANIC_TUPLE_OOB, ReachableSet, TypeKey,
        realized_ty_to_type_key, template_contains_type_arg_ref, template_to_type_key,
    },
    symbols::{CompiledSymbols, internal_baml_sig, trampoline_sig},
};

/// Lowers one reachable MIR function (or flattened lambda) into a finalized
/// Cranelift [`ir::Function`].
pub(crate) fn lower_mir_function(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
    spec: &CompiledFuncSpec,
    profile: RuntimeProfile,
    fb_ctx: &mut FunctionBuilderContext,
    frontend_config: TargetFrontendConfig,
) -> Result<ir::Function, UnsupportedMir> {
    let cl_id = symbols.internal_func_id(spec.id);
    let sig = internal_baml_sig(spec);
    let mut func =
        ir::Function::with_name_signature(ir::UserFuncName::user(0, cl_id.as_u32()), sig);

    let body = spec.mir_body(program);

    let mut builder = FunctionBuilder::new(&mut func, fb_ctx);
    let mut lowerer = FuncLowerer {
        program,
        reach,
        symbols,
        spec,
        body,
        profile,
        builder: &mut builder,
        closure_var: None,
        type_arg_vars: Vec::with_capacity(spec.type_arity),
        local_vars: Vec::with_capacity(body.locals.len()),
        blocks: Vec::with_capacity(body.blocks.len()),
        func_refs: FxHashMap::default(),
        data_gvs: FxHashMap::default(),
        trampoline_sig_ref: None,
    };

    lowerer.lower_body()?;

    // Pre-finalize SSA alias-resolution pass: ensure every resolved `I128`
    // (`Value`) in the function is registered in `stack_map_values` so no
    // GC-managed value can slip past Cranelift's safepoint spiller through
    // trivial-phi elimination / aliasing.
    resolve_and_register_stack_map_values(&mut builder);

    builder.finalize(frontend_config);
    Ok(func)
}

/// Ensures every non-alias `I128` value (representing a 16-byte `Value`) in
/// `builder.func` is registered with `declare_value_needs_stack_map`.
fn resolve_and_register_stack_map_values(builder: &mut FunctionBuilder<'_>) {
    let mut to_mark = Vec::new();
    let mut cursor = builder.func.layout.entry_block();
    while let Some(block) = cursor {
        for &param in builder.func.dfg.block_params(block) {
            if builder.func.dfg.value_type(param) == types::I128 {
                let resolved = builder.func.dfg.resolve_aliases(param);
                to_mark.push(resolved);
            }
        }
        let mut inst_opt = builder.func.layout.first_inst(block);
        while let Some(inst) = inst_opt {
            for &res in builder.func.dfg.inst_results(inst) {
                if builder.func.dfg.value_type(res) == types::I128 {
                    let resolved = builder.func.dfg.resolve_aliases(res);
                    to_mark.push(resolved);
                }
            }
            for &arg in builder.func.dfg.inst_args(inst) {
                if builder.func.dfg.value_type(arg) == types::I128 {
                    let resolved = builder.func.dfg.resolve_aliases(arg);
                    to_mark.push(resolved);
                }
            }
            inst_opt = builder.func.layout.next_inst(inst);
        }
        cursor = builder.func.layout.next_block(block);
    }
    for val in to_mark {
        builder.declare_value_needs_stack_map(val);
    }
}

struct FuncLowerer<'a, 'b> {
    program: &'a LinkedMirProgram,
    reach: &'a ReachableSet,
    symbols: &'a CompiledSymbols,
    spec: &'a CompiledFuncSpec,
    body: &'a MirFunctionBody,
    profile: RuntimeProfile,
    builder: &'b mut FunctionBuilder<'a>,

    closure_var: Option<Variable>,
    type_arg_vars: Vec<Variable>,
    local_vars: Vec<Variable>,
    blocks: Vec<ir::Block>,

    func_refs: FxHashMap<ClFuncId, ir::FuncRef>,
    data_gvs: FxHashMap<DataId, ir::GlobalValue>,
    trampoline_sig_ref: Option<ir::SigRef>,
}

impl<'a> FuncLowerer<'a, '_> {
    /// Reads the `mutator: *mut Mutator` pointer from the target pinned register
    /// (`x21` on `AArch64`, `r15` on `x86_64`) without keeping a live SSA value
    /// across calls.
    #[inline]
    fn mutator(&mut self) -> ir::Value {
        self.builder.ins().get_pinned_reg(types::I64)
    }

    fn unsupported(
        &self,
        construct: impl Into<String>,
        detail: impl Into<String>,
    ) -> UnsupportedMir {
        UnsupportedMir {
            function: self.spec.display_name.clone(),
            construct: construct.into(),
            detail: detail.into(),
        }
    }

    fn func_ref(&mut self, cl_id: ClFuncId) -> ir::FuncRef {
        if let Some(&fref) = self.func_refs.get(&cl_id) {
            return fref;
        }
        let fref = self
            .symbols
            .decls
            .import_func_in_func(cl_id, self.builder.func);
        self.func_refs.insert(cl_id, fref);
        fref
    }

    fn data_addr(&mut self, data_id: DataId) -> ir::Value {
        let gv = if let Some(&gv) = self.data_gvs.get(&data_id) {
            gv
        } else {
            let gv = self
                .symbols
                .decls
                .import_data_in_func(data_id, self.builder.func);
            self.data_gvs.insert(data_id, gv);
            gv
        };
        self.builder.ins().symbol_value(types::I64, gv)
    }

    fn trampoline_sig_ref(&mut self) -> ir::SigRef {
        if let Some(sr) = self.trampoline_sig_ref {
            return sr;
        }
        let sr = self
            .builder
            .import_signature(trampoline_sig(self.symbols.c_conv));
        self.trampoline_sig_ref = Some(sr);
        sr
    }

    /// Packs `(header: I64, payload: I64)` into a GC-tracked `I128` `Value`.
    fn pack_val(&mut self, hdr: ir::Value, pay: ir::Value) -> ir::Value {
        let v = self.builder.ins().iconcat(hdr, pay);
        self.builder.declare_value_needs_stack_map(v);
        v
    }

    /// Splits an `I128` `Value` into `(header: I64, payload: I64)`.
    fn unpack_val(&mut self, val: ir::Value) -> (ir::Value, ir::Value) {
        self.builder.ins().isplit(val)
    }

    fn null_val(&mut self) -> ir::Value {
        let z = self.builder.ins().iconst(types::I64, 0);
        self.pack_val(z, z)
    }

    fn omitted_val(&mut self) -> ir::Value {
        let h = self
            .builder
            .ins()
            .iconst(types::I64, i64::from(tag::OMITTED));
        let z = self.builder.ins().iconst(types::I64, 0);
        self.pack_val(h, z)
    }

    fn bool_val(&mut self, b_i8_or_i64: ir::Value) -> ir::Value {
        let pay = if self.builder.func.dfg.value_type(b_i8_or_i64) == types::I64 {
            b_i8_or_i64
        } else {
            self.builder.ins().uextend(types::I64, b_i8_or_i64)
        };
        let h = self.builder.ins().iconst(types::I64, i64::from(tag::BOOL));
        self.pack_val(h, pay)
    }

    fn int_val(&mut self, n: ir::Value) -> ir::Value {
        let h = self.builder.ins().iconst(types::I64, i64::from(tag::INT));
        self.pack_val(h, n)
    }

    fn float_val(&mut self, f: ir::Value) -> ir::Value {
        let bits = self
            .builder
            .ins()
            .bitcast(types::I64, MemFlagsData::new(), f);
        let h = self.builder.ins().iconst(types::I64, i64::from(tag::FLOAT));
        self.pack_val(h, bits)
    }

    fn ptr_val(&mut self, type_tag: u32, ptr: ir::Value) -> ir::Value {
        let h = self.builder.ins().iconst(types::I64, i64::from(type_tag));
        self.pack_val(h, ptr)
    }

    /// Allocates a 16-byte-aligned stack slot for a single `Value` out-parameter.
    fn alloc_value_slot(&mut self) -> ir::StackSlot {
        self.builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            u32::try_from(VALUE_SIZE).unwrap(),
            4,
        ))
    }

    /// Allocates a 16-byte-aligned stack buffer holding `count` `Value`s.
    fn alloc_value_array_slot(&mut self, count: usize) -> ir::StackSlot {
        let bytes = u32::try_from(count.max(1) * VALUE_SIZE).expect("stack buffer fits u32");
        self.builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            bytes,
            4,
        ))
    }

    fn load_value_from_slot(&mut self, slot: ir::StackSlot) -> ir::Value {
        let addr = self.builder.ins().stack_addr(types::I64, slot, 0);
        let mem = MemFlagsData::trusted();
        let h = self.builder.ins().load(
            types::I64,
            mem,
            addr,
            i32::try_from(VALUE_HEADER_OFFSET).unwrap(),
        );
        let p = self.builder.ins().load(
            types::I64,
            mem,
            addr,
            i32::try_from(VALUE_PAYLOAD_OFFSET).unwrap(),
        );
        self.pack_val(h, p)
    }

    fn store_value_at(&mut self, base: ir::Value, byte_offset: i32, val: ir::Value) {
        let (h, p) = self.unpack_val(val);
        let mem = MemFlagsData::trusted();
        self.builder.ins().store(
            mem,
            h,
            base,
            byte_offset + i32::try_from(VALUE_HEADER_OFFSET).unwrap(),
        );
        self.builder.ins().store(
            mem,
            p,
            base,
            byte_offset + i32::try_from(VALUE_PAYLOAD_OFFSET).unwrap(),
        );
    }

    fn load_value_at(&mut self, base: ir::Value, byte_offset: i32) -> ir::Value {
        let mem = MemFlagsData::trusted();
        let h = self.builder.ins().load(
            types::I64,
            mem,
            base,
            byte_offset + i32::try_from(VALUE_HEADER_OFFSET).unwrap(),
        );
        let p = self.builder.ins().load(
            types::I64,
            mem,
            base,
            byte_offset + i32::try_from(VALUE_PAYLOAD_OFFSET).unwrap(),
        );
        self.pack_val(h, p)
    }

    /// Atomically loads a 16-byte `Value` (`I128`) from a 16-byte-aligned,
    /// shared heap or global slot (`atomic_load.i128` with `relaxed` tear-free
    /// ordering: bare `ldp` on `AArch64` LSE2, bare `vmovdqa` on `x86_64` `+avx`).
    fn load_value_atomic(&mut self, base: ir::Value, byte_offset: i32) -> ir::Value {
        let addr = if byte_offset == 0 {
            base
        } else {
            self.builder.ins().iadd_imm_s(base, i64::from(byte_offset))
        };
        let val = self.builder.ins().atomic_load(
            types::I128,
            MemFlagsData::trusted().with_relaxed(true),
            addr,
        );
        self.builder.declare_value_needs_stack_map(val);
        val
    }

    /// Atomically stores a 16-byte `Value` (`I128`) into a 16-byte-aligned,
    /// writable shared heap or global slot (`atomic_store.i128` with `relaxed`
    /// publication-safe ordering: `dmb ishst ; stp` on `AArch64` LSE2, bare
    /// `vmovdqa` on `x86_64` `+avx`).
    fn store_value_atomic(&mut self, base: ir::Value, byte_offset: i32, val: ir::Value) {
        let addr = if byte_offset == 0 {
            base
        } else {
            self.builder.ins().iadd_imm_s(base, i64::from(byte_offset))
        };
        self.builder
            .ins()
            .atomic_store(MemFlagsData::trusted().with_relaxed(true), val, addr);
    }

    /// Calls a runtime `out: *mut Value` helper via its anchor stub and loads the result.
    fn call_rt_out(&mut self, cl_id: ClFuncId, args_without_out: &[ir::Value]) -> ir::Value {
        let out_slot = self.alloc_value_slot();
        let out_addr = self.builder.ins().stack_addr(types::I64, out_slot, 0);
        let mut args = Vec::with_capacity(args_without_out.len() + 1);
        args.extend_from_slice(args_without_out);
        args.push(out_addr);
        let fref = self.func_ref(cl_id);
        let _ = self.builder.ins().call(fref, &args);
        self.load_value_from_slot(out_slot)
    }

    fn lower_body(&mut self) -> Result<(), UnsupportedMir> {
        // 1. Pre-create Cranelift blocks for every MIR basic block + one prologue entry block.
        let prologue = self.builder.create_block();
        self.builder
            .append_block_params_for_function_params(prologue);
        for _ in 0..self.body.blocks.len() {
            self.blocks.push(self.builder.create_block());
        }

        // 2. Declare GC-tracked `I128` variables for frame type args and MIR locals.
        for _ in 0..self.spec.type_arity {
            let tvar = self.builder.declare_var(types::I128);
            self.builder.declare_var_needs_stack_map(tvar);
            self.type_arg_vars.push(tvar);
        }
        for _ in 0..self.body.locals.len() {
            let var = self.builder.declare_var(types::I128);
            self.builder.declare_var_needs_stack_map(var);
            self.local_vars.push(var);
        }

        // 3. Emit entry prologue.
        self.builder.switch_to_block(prologue);
        let params: Vec<ir::Value> = self.builder.block_params(prologue).to_vec();
        let mut param_cursor = 0usize;

        if self.spec.is_closure {
            let closure_ptr_param = params[param_cursor];
            param_cursor += 1;
            let cvar = self.builder.declare_var(types::I64);
            self.builder.declare_var_needs_stack_map(cvar);
            self.builder.def_var(cvar, closure_ptr_param);
            self.closure_var = Some(cvar);
        }

        // Copy incoming runtime type arguments into `type_arg_vars[0..type_arity]`.
        for t_idx in 0..self.spec.type_arity {
            let hdr = params[param_cursor];
            let pay = params[param_cursor + 1];
            param_cursor += 2;
            let tval = self.pack_val(hdr, pay);
            self.builder.def_var(self.type_arg_vars[t_idx], tval);
        }

        // Initialize all locals to `Value::NULL` so every stack-map slot holds a valid Value.
        let null = self.null_val();
        for idx in 0..self.body.locals.len() {
            self.builder.def_var(self.local_vars[idx], null);
        }

        // Copy incoming arguments into `Local(1..=arity)`, boxing any unboxed
        // call-boundary scalar parameters into uniform GC-tracked `I128` locals.
        for p_idx in 0..self.spec.arity {
            let val = match self.spec.param_abis[p_idx] {
                CallValAbi::Boxed => {
                    let hdr = params[param_cursor];
                    let pay = params[param_cursor + 1];
                    param_cursor += 2;
                    self.pack_val(hdr, pay)
                }
                CallValAbi::Int => {
                    let pay = params[param_cursor];
                    param_cursor += 1;
                    self.int_val(pay)
                }
                CallValAbi::Float => {
                    let f = params[param_cursor];
                    param_cursor += 1;
                    self.float_val(f)
                }
                CallValAbi::Bool => {
                    let b = params[param_cursor];
                    param_cursor += 1;
                    self.bool_val(b)
                }
            };
            let local_idx = 1 + p_idx;
            if local_idx < self.local_vars.len() {
                self.builder.def_var(self.local_vars[local_idx], val);
            }
        }
        debug_assert_eq!(param_cursor, params.len());

        // Wrap any captured parameter in a fresh `CellObject` (matching VM preamble semantics).
        for p_idx in 0..self.spec.arity {
            let local_idx = 1 + p_idx;
            if local_idx < self.body.locals.len() && self.body.locals[local_idx].is_captured {
                let incoming = self.builder.use_var(self.local_vars[local_idx]);
                let (ih, ip) = self.unpack_val(incoming);
                let m = self.mutator();
                let cell =
                    self.call_rt_out(self.symbols.runtime.alloc_cell.call_target(), &[m, ih, ip]);
                self.builder.def_var(self.local_vars[local_idx], cell);
            }
        }

        let entry_bb = self.blocks[self.body.entry.0];
        self.builder.ins().jump(entry_bb, &[]);

        // 4. Lower every MIR basic block.
        for bb_idx in 0..self.body.blocks.len() {
            let mir_bb = &self.body.blocks[bb_idx];
            self.builder.switch_to_block(self.blocks[bb_idx]);
            let unwind = mir_bb.unwind;

            for stmt in &mir_bb.statements {
                self.lower_statement(&stmt.kind, unwind)?;
            }

            if let Some(term) = &mir_bb.terminator {
                self.lower_terminator(term, unwind)?;
            } else {
                self.builder.ins().trap(ir::TrapCode::unwrap_user(1));
            }
        }

        // 5. Seal all blocks once all CFG edges are emitted.
        self.builder.seal_all_blocks();
        Ok(())
    }

    /// Emits a check for `mutator.header.has_exception != 0`. On exception,
    /// routes to `unwind_block` (loading `thrown_value` & `thrown_context` into
    /// its landing locals and clearing the exception flag) or returns early.
    fn emit_exception_check(&mut self, unwind_block: Option<BlockId>) {
        let mem = MemFlagsData::trusted();
        let exc_off = i32::try_from(MUTATOR_HAS_EXCEPTION_OFFSET).unwrap();
        let m = self.mutator();
        let has_exc = self.builder.ins().load(types::I64, mem, m, exc_off);
        let is_exc = self.builder.ins().icmp_imm_s(IntCC::NotEqual, has_exc, 0);

        let exc_bb = self.builder.create_block();
        let cont_bb = self.builder.create_block();
        self.builder.set_cold_block(exc_bb);
        self.builder.ins().brif(is_exc, exc_bb, &[], cont_bb, &[]);

        self.builder.switch_to_block(exc_bb);
        self.emit_unwind_transfer(unwind_block);

        self.builder.switch_to_block(cont_bb);
    }

    /// Transfers control on a known active exception to `unwind_block` or returns.
    fn emit_unwind_transfer(&mut self, unwind_block: Option<BlockId>) {
        if let Some(handler_id) = unwind_block {
            let mem = MemFlagsData::trusted();
            let m = self.mutator();
            let err_val =
                self.load_value_at(m, i32::try_from(MUTATOR_THROWN_VALUE_OFFSET).unwrap());
            let ctx_val =
                self.load_value_at(m, i32::try_from(MUTATOR_THROWN_CONTEXT_OFFSET).unwrap());
            if let Some(landing) = self.body.block(handler_id).landing {
                self.builder
                    .def_var(self.local_vars[landing.error_local.0], err_val);
                self.builder
                    .def_var(self.local_vars[landing.context_local.0], ctx_val);
            }
            // Clear pending exception on mutator before entering catch handler.
            let null = self.null_val();
            self.store_value_at(m, i32::try_from(MUTATOR_THROWN_VALUE_OFFSET).unwrap(), null);
            self.store_value_at(
                m,
                i32::try_from(MUTATOR_THROWN_CONTEXT_OFFSET).unwrap(),
                null,
            );
            let zero = self.builder.ins().iconst(types::I64, 0);
            self.builder.ins().store(
                mem,
                zero,
                m,
                i32::try_from(MUTATOR_HAS_EXCEPTION_OFFSET).unwrap(),
            );
            self.builder.ins().jump(self.blocks[handler_id.0], &[]);
        } else {
            match self.spec.ret_abi {
                CallValAbi::Boxed => {
                    let zero = self.builder.ins().iconst(types::I64, 0);
                    self.builder.ins().return_(&[zero, zero]);
                }
                CallValAbi::Int => {
                    let zero = self.builder.ins().iconst(types::I64, 0);
                    self.builder.ins().return_(&[zero]);
                }
                CallValAbi::Float => {
                    let zero = self.builder.ins().f64const(0.0);
                    self.builder.ins().return_(&[zero]);
                }
                CallValAbi::Bool => {
                    let zero = self.builder.ins().iconst(types::I8, 0);
                    self.builder.ins().return_(&[zero]);
                }
            }
        }
    }

    fn lower_statement(
        &mut self,
        kind: &StatementKind,
        unwind: Option<BlockId>,
    ) -> Result<(), UnsupportedMir> {
        match kind {
            StatementKind::Assign { destination, value } => {
                let val = self.lower_rvalue(value, unwind)?;
                self.write_place(destination, val, unwind)?;
            }
            StatementKind::FreshCell { local, carry_value } => {
                let init_val = if *carry_value {
                    let cell_val = self.builder.use_var(self.local_vars[local.0]);
                    let (_, cell_ptr) = self.unpack_val(cell_val);
                    self.load_value_atomic(cell_ptr, i32::try_from(CELL_VALUE_OFFSET).unwrap())
                } else {
                    self.null_val()
                };
                let (ih, ip) = self.unpack_val(init_val);
                let m = self.mutator();
                let cell =
                    self.call_rt_out(self.symbols.runtime.alloc_cell.call_target(), &[m, ih, ip]);
                self.builder.def_var(self.local_vars[local.0], cell);
            }
            StatementKind::StoreGlobal { global, value } => {
                let val = self.lower_operand(value, unwind)?;
                let mem = MemFlagsData::trusted();
                let m = self.mutator();
                let globals_ptr = self.builder.ins().load(
                    types::I64,
                    mem,
                    m,
                    i32::try_from(MUTATOR_GLOBALS_PTR_OFFSET).unwrap(),
                );
                let slot_off = i32::try_from(global.as_usize() * VALUE_SIZE).unwrap();
                self.store_value_atomic(globals_ptr, slot_off, val);
            }
            StatementKind::VirtualFieldStore {
                iface,
                receiver,
                field_index,
                value,
                ..
            } => {
                let recv = self.lower_operand(receiver, unwind)?;
                let val = self.lower_operand(value, unwind)?;
                let (rh, rp) = self.unpack_val(recv);
                let (vh, vp) = self.unpack_val(val);
                let iface_ptr = self.data_addr(self.symbols.interface_data[&iface.name]);
                let fidx = self
                    .builder
                    .ins()
                    .iconst(types::I32, i64::from(*field_index));
                let m = self.mutator();
                let fref = self.func_ref(self.symbols.runtime.virtual_field_set.call_target());
                let _ = self
                    .builder
                    .ins()
                    .call(fref, &[m, rh, rp, iface_ptr, fidx, vh, vp]);
                self.emit_exception_check(unwind);
            }
            StatementKind::Drop(_) | StatementKind::Nop => {}
            StatementKind::Intrinsic { op, args } => {
                match op {
                    baml_bcu::mir::IntrinsicOp::Log(_) => {
                        if let Some(first) = args.first() {
                            let val = self.lower_operand(first, unwind)?;
                            let (vh, vp) = self.unpack_val(val);
                            let m = self.mutator();
                            let fref = self.func_ref(self.symbols.runtime.eprintln.call_target());
                            let _ = self.builder.ins().call(fref, &[m, vh, vp]);
                            self.emit_exception_check(unwind);
                        }
                    }
                    baml_bcu::mir::IntrinsicOp::BindType(slot) => {
                        let Some(first) = args.first() else {
                            return Err(self.unsupported(
                                "IntrinsicOp::BindType",
                                "BindType missing type operand",
                            ));
                        };
                        let slot_idx = *slot as usize;
                        if slot_idx >= self.type_arg_vars.len() {
                            return Err(self.unsupported(
                                "IntrinsicOp::BindType",
                                format!(
                                    "BindType slot {slot_idx} out of bounds for frame type_arity {}",
                                    self.type_arg_vars.len()
                                ),
                            ));
                        }
                        let tval = self.lower_operand(first, unwind)?;
                        self.builder.def_var(self.type_arg_vars[slot_idx], tval);
                    }
                    baml_bcu::mir::IntrinsicOp::ApplyTraceHook
                    | baml_bcu::mir::IntrinsicOp::BuiltinTraceHook(_) => {
                        // No-op in AOT native mode.
                    }
                }
            }
        }
        Ok(())
    }

    fn lower_operand(
        &mut self,
        op: &Operand,
        unwind: Option<BlockId>,
    ) -> Result<ir::Value, UnsupportedMir> {
        match op {
            Operand::Copy(place) | Operand::Move(place) => self.read_place(place, unwind),
            Operand::Constant(c) => self.lower_constant(c),
        }
    }

    fn lower_constant(&mut self, c: &Constant) -> Result<ir::Value, UnsupportedMir> {
        match c {
            Constant::Null => Ok(self.null_val()),
            Constant::OmittedArg => Ok(self.omitted_val()),
            Constant::Bool(b) => {
                let v = self.builder.ins().iconst(types::I64, i64::from(*b));
                Ok(self.bool_val(v))
            }
            Constant::Int(n) => {
                let v = self.builder.ins().iconst(types::I64, *n);
                Ok(self.int_val(v))
            }
            Constant::Float(f) => {
                #[allow(clippy::cast_possible_wrap)]
                let bits = self.builder.ins().iconst(types::I64, f.to_bits() as i64);
                let h = self.builder.ins().iconst(types::I64, i64::from(tag::FLOAT));
                Ok(self.pack_val(h, bits))
            }
            Constant::String(s) => {
                let idx = self.reach.string_index(s);
                let ptr = self.data_addr(self.symbols.string_data[idx]);
                Ok(self.ptr_val(tag::STRING, ptr))
            }
            Constant::EnumVariant { enum_ref, index } => {
                let did = self.symbols.enum_variant_data[&(*enum_ref, *index)];
                let ptr = self.data_addr(did);
                Ok(self.ptr_val(tag::ENUM_VARIANT, ptr))
            }
            Constant::Function(fid) => {
                if let Some(&did) = self.symbols.raw_func_data.get(fid) {
                    let ptr = self.data_addr(did);
                    Ok(self.ptr_val(tag::RAW_FUNCTION, ptr))
                } else {
                    Err(self.unsupported(
                        "Constant::Function",
                        format!("function FuncId({}) has no RawFunctionObject", fid.raw()),
                    ))
                }
            }
            Constant::GenericFunction {
                func: fid,
                type_args,
            } => {
                if !type_args.is_empty() {
                    return Err(self.unsupported(
                        "Constant::GenericFunction",
                        "specialized generic function values are not yet supported as first-class values in AOT",
                    ));
                }
                if let Some(&did) = self.symbols.raw_func_data.get(fid) {
                    let ptr = self.data_addr(did);
                    Ok(self.ptr_val(tag::RAW_FUNCTION, ptr))
                } else {
                    Err(self.unsupported(
                        "Constant::GenericFunction",
                        format!("function FuncId({}) has no RawFunctionObject", fid.raw()),
                    ))
                }
            }
            Constant::GlobalItem(gid) => {
                let mem = MemFlagsData::trusted();
                let m = self.mutator();
                let globals_ptr = self.builder.ins().load(
                    types::I64,
                    mem,
                    m,
                    i32::try_from(MUTATOR_GLOBALS_PTR_OFFSET).unwrap(),
                );
                let slot_off = i32::try_from(gid.as_usize() * VALUE_SIZE).unwrap();
                Ok(self.load_value_atomic(globals_ptr, slot_off))
            }
            Constant::GlobalInitializer(_) => Err(self.unsupported(
                "Constant::GlobalInitializer",
                "not usable as a runtime value",
            )),
            Constant::Bigint(_) => {
                Err(self.unsupported("Constant::Bigint", "bigint constants not yet supported"))
            }
        }
    }

    /// Computes the byte offset from `base_ptr` to field `field` on an
    /// `InstanceObject` (accounting for `generic_count`) or `TupleObject`.
    fn compute_field_byte_offset(
        &mut self,
        base_val: ir::Value,
        base_place: &Place,
        field: usize,
    ) -> ir::Value {
        // Fast path: if static MIR type tells us the exact class or tuple, avoid dynamic dispatch.
        if let Some(ty) = self.static_place_ty(base_place) {
            match ty {
                RuntimeTy::Class(cid, _) => {
                    if let LocalTypeDecl::Class(cls) = &self.program.type_def(*cid).1.decl {
                        let slot = (cls.generic_param_count as usize) + field;
                        let off = INSTANCE_SLOTS_OFFSET + slot * VALUE_SIZE;
                        return self
                            .builder
                            .ins()
                            .iconst(types::I64, i64::try_from(off).unwrap());
                    }
                }
                RuntimeTy::Tuple(_) => {
                    let off = TUPLE_SLOTS_OFFSET + field * VALUE_SIZE;
                    return self
                        .builder
                        .ins()
                        .iconst(types::I64, i64::try_from(off).unwrap());
                }
                _ => {}
            }
        }

        // General path: inspect tag at runtime. If `INSTANCE`, add `class.generic_count`.
        let (hdr, ptr) = self.unpack_val(base_val);
        let type_id = self
            .builder
            .ins()
            .band_imm_u(hdr, i64::try_from(TYPE_ID_MASK).unwrap());
        let is_inst =
            self.builder
                .ins()
                .icmp_imm_s(IntCC::Equal, type_id, i64::from(tag::INSTANCE));

        let inst_bb = self.builder.create_block();
        let other_bb = self.builder.create_block();
        let merge_bb = self.builder.create_block();
        self.builder.append_block_param(merge_bb, types::I64);

        self.builder
            .ins()
            .brif(is_inst, inst_bb, &[], other_bb, &[]);

        self.builder.switch_to_block(inst_bb);
        let mem = MemFlagsData::trusted();
        let cls_ptr = self.builder.ins().load(
            types::I64,
            mem,
            ptr,
            i32::try_from(INSTANCE_CLASS_OFFSET).unwrap(),
        );
        let gcount32 = self.builder.ins().load(
            types::I32,
            mem,
            cls_ptr,
            i32::try_from(CLASS_GENERIC_COUNT_OFFSET).unwrap(),
        );
        let gcount = self.builder.ins().uextend(types::I64, gcount32);
        let slot = self
            .builder
            .ins()
            .iadd_imm_s(gcount, i64::try_from(field).unwrap());
        let slot_bytes = self
            .builder
            .ins()
            .imul_imm_s(slot, i64::try_from(VALUE_SIZE).unwrap());
        let inst_off = self
            .builder
            .ins()
            .iadd_imm_s(slot_bytes, i64::try_from(INSTANCE_SLOTS_OFFSET).unwrap());
        self.builder.ins().jump(merge_bb, &[inst_off.into()]);

        self.builder.switch_to_block(other_bb);
        let tup_off = self.builder.ins().iconst(
            types::I64,
            i64::try_from(TUPLE_SLOTS_OFFSET + field * VALUE_SIZE).unwrap(),
        );
        self.builder.ins().jump(merge_bb, &[tup_off.into()]);

        self.builder.switch_to_block(merge_bb);
        self.builder.block_params(merge_bb)[0]
    }

    fn static_place_ty(&self, place: &Place) -> Option<&'a RuntimeTy> {
        match place {
            Place::Local(l) if !self.body.locals[l.0].is_captured => {
                Some(&self.body.locals[l.0].ty)
            }
            Place::Deref(CellId::Local(l)) => Some(&self.body.locals[l.0].ty),
            Place::Deref(CellId::Capture(idx)) => self.body.captures.get(*idx)?.as_ref(),
            Place::Field { base, field } => {
                if let Some(RuntimeTy::Class(cid, _)) = self.static_place_ty(base)
                    && let LocalTypeDecl::Class(cls) = &self.program.type_def(*cid).1.decl
                {
                    return cls.fields.get(*field).map(|f| &f.ty);
                }
                None
            }
            _ => None,
        }
    }

    fn read_cell_ptr(&mut self, cell: CellId) -> Result<ir::Value, UnsupportedMir> {
        match cell {
            CellId::Local(l) => {
                let cell_val = self.builder.use_var(self.local_vars[l.0]);
                let (_, ptr) = self.unpack_val(cell_val);
                Ok(ptr)
            }
            CellId::Capture(idx) => {
                let cap_val = self.read_capture(idx)?;
                let (_, ptr) = self.unpack_val(cap_val);
                Ok(ptr)
            }
        }
    }

    fn read_capture(&mut self, idx: usize) -> Result<ir::Value, UnsupportedMir> {
        let Some(cvar) = self.closure_var else {
            return Err(self.unsupported("Place::Capture", "capture read in non-closure function"));
        };
        let clo_ptr = self.builder.use_var(cvar);
        let off = i32::try_from(CLOSURE_CAPTURES_OFFSET + idx * VALUE_SIZE).unwrap();
        Ok(self.load_value_atomic(clo_ptr, off))
    }

    fn read_place(
        &mut self,
        place: &Place,
        unwind: Option<BlockId>,
    ) -> Result<ir::Value, UnsupportedMir> {
        match place {
            Place::Local(l) => Ok(self.builder.use_var(self.local_vars[l.0])),
            Place::Capture(idx) => self.read_capture(*idx),
            Place::Deref(cell) => {
                let cell_ptr = self.read_cell_ptr(*cell)?;
                Ok(self.load_value_atomic(cell_ptr, i32::try_from(CELL_VALUE_OFFSET).unwrap()))
            }
            Place::Field { base, field } => {
                let base_val = self.read_place(base, unwind)?;
                let off = self.compute_field_byte_offset(base_val, base, *field);
                let (_, base_ptr) = self.unpack_val(base_val);
                let field_addr = self.builder.ins().iadd(base_ptr, off);
                Ok(self.load_value_atomic(field_addr, 0))
            }
            Place::Index { base, index, kind } => {
                let base_val = self.read_place(base, unwind)?;
                let idx_val = self.builder.use_var(self.local_vars[index.0]);
                match kind {
                    IndexKind::Array => {
                        let (ah, ap) = self.unpack_val(base_val);
                        let (_, idx_i64) = self.unpack_val(idx_val);
                        let m = self.mutator();
                        let res = self.call_rt_out(
                            self.symbols.runtime.array_get.call_target(),
                            &[m, ah, ap, idx_i64],
                        );
                        self.emit_exception_check(unwind);
                        Ok(res)
                    }
                    IndexKind::Map => {
                        let (mh, mp) = self.unpack_val(base_val);
                        let (kh, kp) = self.unpack_val(idx_val);
                        let m = self.mutator();
                        let res = self.call_rt_out(
                            self.symbols.runtime.map_get.call_target(),
                            &[m, mh, mp, kh, kp],
                        );
                        self.emit_exception_check(unwind);
                        Ok(res)
                    }
                    IndexKind::Tuple => {
                        let (_, base_ptr) = self.unpack_val(base_val);
                        let (_, idx_i64) = self.unpack_val(idx_val);
                        self.emit_tuple_bounds_check(base_ptr, idx_i64, unwind);
                        let byte_off = self
                            .builder
                            .ins()
                            .imul_imm_s(idx_i64, i64::try_from(VALUE_SIZE).unwrap());
                        let elem_off = self
                            .builder
                            .ins()
                            .iadd_imm_s(byte_off, i64::try_from(TUPLE_SLOTS_OFFSET).unwrap());
                        let addr = self.builder.ins().iadd(base_ptr, elem_off);
                        Ok(self.load_value_atomic(addr, 0))
                    }
                }
            }
        }
    }

    fn write_place(
        &mut self,
        place: &Place,
        val: ir::Value,
        unwind: Option<BlockId>,
    ) -> Result<(), UnsupportedMir> {
        match place {
            Place::Local(l) => {
                self.builder.def_var(self.local_vars[l.0], val);
                Ok(())
            }
            Place::Capture(idx) => {
                let Some(cvar) = self.closure_var else {
                    return Err(self.unsupported("Place::Capture", "capture write in non-closure"));
                };
                let clo_ptr = self.builder.use_var(cvar);
                let off = i32::try_from(CLOSURE_CAPTURES_OFFSET + idx * VALUE_SIZE).unwrap();
                self.store_value_atomic(clo_ptr, off, val);
                Ok(())
            }
            Place::Deref(cell) => {
                let cell_ptr = self.read_cell_ptr(*cell)?;
                self.store_value_atomic(cell_ptr, i32::try_from(CELL_VALUE_OFFSET).unwrap(), val);
                Ok(())
            }
            Place::Field { base, field } => {
                let base_val = self.read_place(base, unwind)?;
                let off = self.compute_field_byte_offset(base_val, base, *field);
                let (_, base_ptr) = self.unpack_val(base_val);
                let field_addr = self.builder.ins().iadd(base_ptr, off);
                self.store_value_atomic(field_addr, 0, val);
                Ok(())
            }
            Place::Index { base, index, kind } => {
                let base_val = self.read_place(base, unwind)?;
                let idx_val = self.builder.use_var(self.local_vars[index.0]);
                match kind {
                    IndexKind::Array => {
                        let (ah, ap) = self.unpack_val(base_val);
                        let (_, idx_i64) = self.unpack_val(idx_val);
                        let (vh, vp) = self.unpack_val(val);
                        let m = self.mutator();
                        let fref = self.func_ref(self.symbols.runtime.array_set.call_target());
                        let _ = self.builder.ins().call(fref, &[m, ah, ap, idx_i64, vh, vp]);
                        self.emit_exception_check(unwind);
                        Ok(())
                    }
                    IndexKind::Map => {
                        let (mh, mp) = self.unpack_val(base_val);
                        let (kh, kp) = self.unpack_val(idx_val);
                        let (vh, vp) = self.unpack_val(val);
                        let m = self.mutator();
                        let fref = self.func_ref(self.symbols.runtime.map_set.call_target());
                        let _ = self.builder.ins().call(fref, &[m, mh, mp, kh, kp, vh, vp]);
                        self.emit_exception_check(unwind);
                        Ok(())
                    }
                    IndexKind::Tuple => {
                        let (_, base_ptr) = self.unpack_val(base_val);
                        let (_, idx_i64) = self.unpack_val(idx_val);
                        self.emit_tuple_bounds_check(base_ptr, idx_i64, unwind);
                        let byte_off = self
                            .builder
                            .ins()
                            .imul_imm_s(idx_i64, i64::try_from(VALUE_SIZE).unwrap());
                        let elem_off = self
                            .builder
                            .ins()
                            .iadd_imm_s(byte_off, i64::try_from(TUPLE_SLOTS_OFFSET).unwrap());
                        let addr = self.builder.ins().iadd(base_ptr, elem_off);
                        self.store_value_atomic(addr, 0, val);
                        Ok(())
                    }
                }
            }
        }
    }

    fn lower_rvalue(
        &mut self,
        rvalue: &Rvalue,
        unwind: Option<BlockId>,
    ) -> Result<ir::Value, UnsupportedMir> {
        match rvalue {
            Rvalue::Use(op) | Rvalue::Narrow(op) | Rvalue::Widen(op) => {
                self.lower_operand(op, unwind)
            }
            Rvalue::TraceHookSettings { .. } => Ok(self.null_val()),
            Rvalue::IsOmitted(place) => {
                let v = self.read_place(place, unwind)?;
                let (h, _) = self.unpack_val(v);
                let tid = self
                    .builder
                    .ins()
                    .band_imm_u(h, i64::try_from(TYPE_ID_MASK).unwrap());
                let is_om =
                    self.builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::OMITTED));
                Ok(self.bool_val(is_om))
            }
            Rvalue::Take(place) => self.read_place(place, unwind),
            Rvalue::BinaryOp {
                op,
                kind,
                left,
                right,
            } => self.lower_binop(*op, *kind, left, right, unwind),
            Rvalue::UnaryOp { op, operand } => self.lower_unary(*op, operand, unwind),
            Rvalue::Convert { from, to, operand } => {
                let v = self.lower_operand(operand, unwind)?;
                match (from, to) {
                    (OperandKind::Int, OperandKind::Float) => {
                        let (_, pay) = self.unpack_val(v);
                        let f = self.builder.ins().fcvt_from_sint(types::F64, pay);
                        Ok(self.float_val(f))
                    }
                    _ => Err(self.unsupported(
                        "Rvalue::Convert",
                        format!("unsupported conversion {from} -> {to}"),
                    )),
                }
            }
            Rvalue::ConcatStrings(operands) => {
                if operands.is_empty() {
                    let empty = self.builder.ins().iconst(types::I64, 0);
                    let m = self.mutator();
                    return Ok(self.call_rt_out(
                        self.symbols.runtime.alloc_string.call_target(),
                        &[m, empty, empty],
                    ));
                }
                let mut vals = Vec::with_capacity(operands.len());
                for op in operands {
                    vals.push(self.lower_operand(op, unwind)?);
                }
                let mut acc = vals[0];
                for &rhs in &vals[1..] {
                    let (ah, ap) = self.unpack_val(acc);
                    let (bh, bp) = self.unpack_val(rhs);
                    let m = self.mutator();
                    acc = self.call_rt_out(
                        self.symbols.runtime.string_concat.call_target(),
                        &[m, ah, ap, bh, bp],
                    );
                }
                Ok(acc)
            }
            Rvalue::Array(elem_ty, elems) => {
                let elem_ty_val = self.eval_ty_template_val(elem_ty, "Rvalue::Array")?;
                let (_, elem_ty_ptr) = self.unpack_val(elem_ty_val);
                let mut eval_elems = Vec::with_capacity(elems.len());
                for op in elems {
                    eval_elems.push(self.lower_operand(op, unwind)?);
                }
                let cap = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::try_from(eval_elems.len()).unwrap());
                let m = self.mutator();
                let arr = self.call_rt_out(
                    self.symbols.runtime.alloc_array.call_target(),
                    &[m, cap, elem_ty_ptr],
                );
                for elem in eval_elems {
                    let (ah, ap) = self.unpack_val(arr);
                    let (eh, ep) = self.unpack_val(elem);
                    let m = self.mutator();
                    let fref = self.func_ref(self.symbols.runtime.array_push.call_target());
                    let _ = self.builder.ins().call(fref, &[m, ah, ap, eh, ep]);
                }
                Ok(arr)
            }
            Rvalue::Map(key_ty, val_ty, entries) => {
                let k_val = self.eval_ty_template_val(key_ty, "Rvalue::Map")?;
                let v_val = self.eval_ty_template_val(val_ty, "Rvalue::Map")?;
                let (_, k_ptr) = self.unpack_val(k_val);
                let (_, v_ptr) = self.unpack_val(v_val);
                let mut eval_entries = Vec::with_capacity(entries.len());
                for (k, v) in entries {
                    let kv = self.lower_operand(k, unwind)?;
                    let vv = self.lower_operand(v, unwind)?;
                    eval_entries.push((kv, vv));
                }
                let cap = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::try_from(eval_entries.len()).unwrap());
                let m = self.mutator();
                let map = self.call_rt_out(
                    self.symbols.runtime.alloc_map.call_target(),
                    &[m, cap, k_ptr, v_ptr],
                );
                for (kv, vv) in eval_entries {
                    let (mh, mp) = self.unpack_val(map);
                    let (kh, kp) = self.unpack_val(kv);
                    let (vh, vp) = self.unpack_val(vv);
                    let m = self.mutator();
                    let fref = self.func_ref(self.symbols.runtime.map_set.call_target());
                    let _ = self.builder.ins().call(fref, &[m, mh, mp, kh, kp, vh, vp]);
                    self.emit_exception_check(unwind);
                }
                Ok(map)
            }
            Rvalue::Aggregate { kind, fields } => self.lower_aggregate(kind, fields, unwind),
            Rvalue::Discriminant(place) => {
                let val = self.read_place(place, unwind)?;
                let (_, ptr) = self.unpack_val(val);
                let mem = MemFlagsData::trusted();
                let disc32 = self.builder.ins().load(
                    types::I32,
                    mem,
                    ptr,
                    i32::try_from(ENUM_VARIANT_DISCRIMINANT_OFFSET).unwrap(),
                );
                let disc64 = self.builder.ins().uextend(types::I64, disc32);
                Ok(self.int_val(disc64))
            }
            Rvalue::TypeTag(place) => {
                let val = self.read_place(place, unwind)?;
                let t = self.emit_type_tag_i64(val);
                Ok(self.int_val(t))
            }
            Rvalue::IsTypeTag {
                operand,
                tag: target_tag,
            } => {
                let val = self.lower_operand(operand, unwind)?;
                if *target_tag == typetag::PANIC {
                    let is_panic = self.emit_is_panic_bool(val);
                    Ok(self.bool_val(is_panic))
                } else {
                    let actual = self.emit_type_tag_i64(val);
                    let eq = self
                        .builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, actual, *target_tag);
                    Ok(self.bool_val(eq))
                }
            }
            Rvalue::IsType { operand, test } => {
                let val = self.lower_operand(operand, unwind)?;
                let res_b = self.emit_type_test_bool(val, test)?;
                Ok(self.bool_val(res_b))
            }
            Rvalue::Len(place) => {
                let val = self.read_place(place, unwind)?;
                let len_i64 = self.emit_len_i64(val);
                Ok(self.int_val(len_i64))
            }
            Rvalue::MakeClosure {
                lambda_idx,
                captures,
                type_arg_templates,
            } => {
                if !type_arg_templates.is_empty() {
                    return Err(self.unsupported(
                        "Rvalue::MakeClosure",
                        "generic closures with runtime type_arg_templates are not yet supported in AOT",
                    ));
                }
                let (root_fid, mut child_path) = match &self.spec.key {
                    CompiledFuncKey::TopLevel(fid) => (*fid, Vec::new()),
                    CompiledFuncKey::Lambda { root, path } => (*root, path.clone()),
                };
                child_path.push(*lambda_idx);
                let lam_cfid = self
                    .reach
                    .lambda_func_id(root_fid, &child_path)
                    .ok_or_else(|| {
                        self.unsupported(
                            "Rvalue::MakeClosure",
                            format!("lambda {child_path:?} not found in reachable set"),
                        )
                    })?;
                if self.reach.funcs[lam_cfid.0 as usize].type_arity > 0 {
                    return Err(self.unsupported(
                        "Rvalue::MakeClosure",
                        "closures binding runtime type parameters are not yet supported in AOT",
                    ));
                }
                let tramp_cl_id = self.symbols.trampolines[&lam_cfid];
                let tramp_fref = self.func_ref(tramp_cl_id);
                let fn_ptr = self.builder.ins().func_addr(types::I64, tramp_fref);

                let mut eval_caps = Vec::with_capacity(captures.len());
                for c in captures {
                    eval_caps.push(self.lower_operand(c, unwind)?);
                }

                let cap_count = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::try_from(eval_caps.len()).unwrap());
                let caps_ptr = if eval_caps.is_empty() {
                    self.builder.ins().iconst(types::I64, 0)
                } else {
                    let slot = self.alloc_value_array_slot(eval_caps.len());
                    let base = self.builder.ins().stack_addr(types::I64, slot, 0);
                    for (i, cv) in eval_caps.iter().enumerate() {
                        self.store_value_at(base, i32::try_from(i * VALUE_SIZE).unwrap(), *cv);
                    }
                    base
                };

                let frame_ptr = self.builder.ins().iconst(types::I64, 0);
                let layout_id = self.builder.ins().iconst(types::I32, 0);
                let m = self.mutator();
                Ok(self.call_rt_out(
                    self.symbols.runtime.alloc_closure.call_target(),
                    &[m, fn_ptr, frame_ptr, layout_id, caps_ptr, cap_count],
                ))
            }
            Rvalue::MakeBoundMethod {
                func,
                receiver,
                frame,
            } => {
                let cfid = self.reach.compiled_func_id(*func).ok_or_else(|| {
                    self.unsupported(
                        "Rvalue::MakeBoundMethod",
                        format!(
                            "target method FuncId({}) is not a compiled bytecode function",
                            func.raw()
                        ),
                    )
                })?;
                let target_spec = &self.reach.funcs[cfid.0 as usize];
                match frame {
                    baml_bcu::mir::BoundFrame::Explicit(ts) if !ts.is_empty() => {
                        return Err(self.unsupported(
                            "Rvalue::MakeBoundMethod",
                            "generic bound methods with explicit type arguments are not yet supported in AOT",
                        ));
                    }
                    baml_bcu::mir::BoundFrame::Receiver if target_spec.type_arity > 0 => {
                        return Err(self.unsupported(
                            "Rvalue::MakeBoundMethod",
                            "generic bound methods carrying receiver type frames are not yet supported in AOT",
                        ));
                    }
                    _ => {}
                }
                let tramp_cl_id = self.symbols.trampolines[&cfid];
                let tramp_fref = self.func_ref(tramp_cl_id);
                let fn_ptr = self.builder.ins().func_addr(types::I64, tramp_fref);
                let recv = self.lower_operand(receiver, unwind)?;
                let (rh, rp) = self.unpack_val(recv);
                let layout_id = self.builder.ins().iconst(types::I32, 0);
                let m = self.mutator();
                Ok(self.call_rt_out(
                    self.symbols.runtime.alloc_bound_method.call_target(),
                    &[m, fn_ptr, layout_id, rh, rp],
                ))
            }
            Rvalue::VirtualFieldAccess {
                iface,
                receiver,
                field_index,
                ..
            } => {
                let recv = self.lower_operand(receiver, unwind)?;
                let (rh, rp) = self.unpack_val(recv);
                let iface_ptr = self.data_addr(self.symbols.interface_data[&iface.name]);
                let fidx = self
                    .builder
                    .ins()
                    .iconst(types::I32, i64::from(*field_index));
                let m = self.mutator();
                let res = self.call_rt_out(
                    self.symbols.runtime.virtual_field_get.call_target(),
                    &[m, rh, rp, iface_ptr, fidx],
                );
                self.emit_exception_check(unwind);
                Ok(res)
            }
            Rvalue::LoadType(tmpl) => self.eval_ty_template_val(tmpl, "Rvalue::LoadType"),
            Rvalue::MakeGenericFunction {
                func,
                type_arg_templates,
            } => {
                if !type_arg_templates.is_empty() {
                    return Err(self.unsupported(
                        "Rvalue::MakeGenericFunction",
                        "runtime generic function instantiation with type arguments not yet supported in AOT",
                    ));
                }
                if let Some(&did) = self.symbols.raw_func_data.get(func) {
                    let ptr = self.data_addr(did);
                    Ok(self.ptr_val(tag::RAW_FUNCTION, ptr))
                } else {
                    Err(self.unsupported(
                        "Rvalue::MakeGenericFunction",
                        format!("function FuncId({}) has no RawFunctionObject", func.raw()),
                    ))
                }
            }
            Rvalue::MakeGenericFunctionFromValue {
                value,
                type_arg_templates,
            } => {
                if !type_arg_templates.is_empty() {
                    return Err(self.unsupported(
                        "Rvalue::MakeGenericFunctionFromValue",
                        "runtime generic function instantiation with type arguments not yet supported in AOT",
                    ));
                }
                self.lower_operand(value, unwind)
            }
            Rvalue::Uint8Array(_) => {
                Err(self.unsupported("Rvalue::Uint8Array", "uint8array literal not yet supported"))
            }
            Rvalue::SatisfiesBound { .. } => Err(self.unsupported(
                "Rvalue::SatisfiesBound",
                "runtime bound check not yet supported",
            )),
            Rvalue::MakeVirtualBoundMethod { .. } => Err(self.unsupported(
                "Rvalue::MakeVirtualBoundMethod",
                "virtual bound methods not yet supported",
            )),
            Rvalue::MakeVirtualFunction { .. } => Err(self.unsupported(
                "Rvalue::MakeVirtualFunction",
                "virtual functions not yet supported",
            )),
            Rvalue::CurrentPackage => Err(self.unsupported(
                "Rvalue::CurrentPackage",
                "reflect.Package.current() not yet supported in AOT",
            )),
        }
    }

    fn lower_aggregate(
        &mut self,
        kind: &AggregateKind,
        fields: &[Operand],
        unwind: Option<BlockId>,
    ) -> Result<ir::Value, UnsupportedMir> {
        match kind {
            AggregateKind::Class {
                class,
                type_arg_templates,
                finalizable,
            } => {
                let mut eval_type_args = Vec::with_capacity(type_arg_templates.len());
                for tmpl in type_arg_templates {
                    eval_type_args.push(self.eval_ty_template_val(tmpl, "AggregateKind::Class")?);
                }

                let mut eval_fields = Vec::with_capacity(fields.len());
                for f in fields {
                    eval_fields.push(self.lower_operand(f, unwind)?);
                }

                let (generic_count, field_count, has_cleanup, is_panic) =
                    match &self.program.type_def(*class).1.decl {
                        LocalTypeDecl::Class(cls) => {
                            let (pkg_idx, td) = self.program.type_def(*class);
                            let is_panic =
                                matches!(
                                    self.program.package(*pkg_idx).kind,
                                    baml_mir_linker::PackageKind::Language(
                                        baml_base::LangPackage::Baml
                                    )
                                ) && td.namespace.first().is_some_and(|n| n.as_str() == "panics");
                            (
                                cls.generic_param_count as usize,
                                cls.fields.len(),
                                cls.cleanup.is_some(),
                                is_panic,
                            )
                        }
                        _ => (0, eval_fields.len(), false, false),
                    };

                if eval_fields.len() > field_count {
                    return Err(self.unsupported(
                        "AggregateKind::Class",
                        format!(
                            "field count mismatch: got {} field values for class with {field_count} declared fields",
                            eval_fields.len()
                        ),
                    ));
                }

                let slot_count = generic_count + field_count;
                let alloc_size = InstanceObject::alloc_size(slot_count);
                let class_ptr = self.data_addr(self.symbols.class_data[class]);

                // Finalizable instances (or classes with cleanup hooks) and `RuntimeProfile::Checked`
                // go through the runtime slow path (`baml_rt_alloc_instance` registers cleanup
                // finalizers and fires `BAML_GC_STRESS=1` on every alloc).
                let inst_val =
                    if *finalizable || has_cleanup || self.profile == RuntimeProfile::Checked {
                        let m = self.mutator();
                        self.call_rt_out(
                            self.symbols.runtime.alloc_instance.call_target(),
                            &[m, class_ptr],
                        )
                    } else {
                        // Inline bump-allocation fast path -> `baml_anchor_alloc` slow path.
                        // Compute `rem = limit_ptr - cur_ptr` and check `rem >= alloc_size`
                        // (unsigned) to prevent pointer-addition overflow wrap-around.
                        let mem = MemFlagsData::trusted();
                        let m = self.mutator();
                        let cur_ptr = self.builder.ins().load(
                            types::I64,
                            mem,
                            m,
                            i32::try_from(MUTATOR_ALLOC_PTR_OFFSET).unwrap(),
                        );
                        let limit_ptr = self.builder.ins().load(
                            types::I64,
                            mem,
                            m,
                            i32::try_from(MUTATOR_ALLOC_LIMIT_OFFSET).unwrap(),
                        );
                        let alloc_sz_val = self
                            .builder
                            .ins()
                            .iconst(types::I64, i64::try_from(alloc_size).unwrap());
                        let rem = self.builder.ins().isub(limit_ptr, cur_ptr);
                        let fits = self.builder.ins().icmp(
                            IntCC::UnsignedGreaterThanOrEqual,
                            rem,
                            alloc_sz_val,
                        );

                        let fast_bb = self.builder.create_block();
                        let slow_bb = self.builder.create_block();
                        let done_bb = self.builder.create_block();
                        self.builder.set_cold_block(slow_bb);
                        self.builder.append_block_param(done_bb, types::I64);

                        self.builder.ins().brif(fits, fast_bb, &[], slow_bb, &[]);

                        self.builder.switch_to_block(fast_bb);
                        let next_ptr = self.builder.ins().iadd(cur_ptr, alloc_sz_val);
                        self.builder.ins().store(
                            mem,
                            next_ptr,
                            m,
                            i32::try_from(MUTATOR_ALLOC_PTR_OFFSET).unwrap(),
                        );
                        self.builder.ins().jump(done_bb, &[cur_ptr.into()]);

                        self.builder.switch_to_block(slow_bb);
                        let m_slow = self.mutator();
                        let fref = self.func_ref(self.symbols.runtime.alloc.call_target());
                        let call = self.builder.ins().call(fref, &[m_slow, alloc_sz_val]);
                        let slow_ptr = self.builder.inst_results(call)[0];
                        self.builder.ins().jump(done_bb, &[slow_ptr.into()]);

                        self.builder.switch_to_block(done_bb);
                        let raw_ptr = self.builder.block_params(done_bb)[0];

                        let mut obj_hdr = ObjectHeader::new(tag::INSTANCE);
                        if is_panic {
                            obj_hdr = obj_hdr.with_panic();
                        }
                        #[allow(clippy::cast_possible_wrap)]
                        let hdr_const = self.builder.ins().iconst(types::I64, obj_hdr.0 as i64);
                        self.builder.ins().store(mem, hdr_const, raw_ptr, 0);
                        self.builder.ins().store(
                            mem,
                            class_ptr,
                            raw_ptr,
                            i32::try_from(INSTANCE_CLASS_OFFSET).unwrap(),
                        );
                        self.ptr_val(tag::INSTANCE, raw_ptr)
                    };

                // Write `[generics ++ fields]` into ALL `slot_count` instance slots
                // (explicitly zero-initializing any unwritten trailing slots to `Value::NULL`
                // so Cheney GC never reads uninitialized memory).
                let (_, inst_ptr) = self.unpack_val(inst_val);
                let null = self.null_val();
                for gi in 0..generic_count {
                    let gval = eval_type_args.get(gi).copied().unwrap_or(null);
                    let off = i32::try_from(INSTANCE_SLOTS_OFFSET + gi * VALUE_SIZE).unwrap();
                    self.store_value_at(inst_ptr, off, gval);
                }
                for fi in 0..field_count {
                    let fval = eval_fields.get(fi).copied().unwrap_or(null);
                    let off =
                        i32::try_from(INSTANCE_SLOTS_OFFSET + (generic_count + fi) * VALUE_SIZE)
                            .unwrap();
                    self.store_value_at(inst_ptr, off, fval);
                }

                Ok(inst_val)
            }
            AggregateKind::Tuple { .. } => {
                let mut eval_elems = Vec::with_capacity(fields.len());
                for f in fields {
                    eval_elems.push(self.lower_operand(f, unwind)?);
                }
                let len_val = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::try_from(eval_elems.len()).unwrap());
                let elems_ptr = if eval_elems.is_empty() {
                    self.builder.ins().iconst(types::I64, 0)
                } else {
                    let slot = self.alloc_value_array_slot(eval_elems.len());
                    let base = self.builder.ins().stack_addr(types::I64, slot, 0);
                    for (i, ev) in eval_elems.iter().enumerate() {
                        self.store_value_at(base, i32::try_from(i * VALUE_SIZE).unwrap(), *ev);
                    }
                    base
                };
                let m = self.mutator();
                Ok(self.call_rt_out(
                    self.symbols.runtime.alloc_tuple.call_target(),
                    &[m, elems_ptr, len_val],
                ))
            }
            AggregateKind::Array => {
                let mut eval_elems = Vec::with_capacity(fields.len());
                for f in fields {
                    eval_elems.push(self.lower_operand(f, unwind)?);
                }
                let cap = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::try_from(eval_elems.len()).unwrap());
                let elem_ty_ptr = self
                    .data_addr(self.symbols.type_data[self.reach.type_index(&TypeKey::Unknown)]);
                let m = self.mutator();
                let arr = self.call_rt_out(
                    self.symbols.runtime.alloc_array.call_target(),
                    &[m, cap, elem_ty_ptr],
                );
                for ev in eval_elems {
                    let (ah, ap) = self.unpack_val(arr);
                    let (eh, ep) = self.unpack_val(ev);
                    let m = self.mutator();
                    let fref = self.func_ref(self.symbols.runtime.array_push.call_target());
                    let _ = self.builder.ins().call(fref, &[m, ah, ap, eh, ep]);
                }
                Ok(arr)
            }
        }
    }

    fn lower_binop(
        &mut self,
        op: BinOp,
        kind: OperandKind,
        left: &Operand,
        right: &Operand,
        unwind: Option<BlockId>,
    ) -> Result<ir::Value, UnsupportedMir> {
        let lv = self.lower_operand(left, unwind)?;
        let rv = self.lower_operand(right, unwind)?;

        match kind {
            OperandKind::Int => {
                let (_, l) = self.unpack_val(lv);
                let (_, r) = self.unpack_val(rv);
                match op {
                    BinOp::Add => {
                        let res = self.builder.ins().iadd(l, r);
                        Ok(self.int_val(res))
                    }
                    BinOp::Sub => {
                        let res = self.builder.ins().isub(l, r);
                        Ok(self.int_val(res))
                    }
                    BinOp::Mul => {
                        let res = self.builder.ins().imul(l, r);
                        Ok(self.int_val(res))
                    }
                    BinOp::BitAnd => {
                        let res = self.builder.ins().band(l, r);
                        Ok(self.int_val(res))
                    }
                    BinOp::BitOr => {
                        let res = self.builder.ins().bor(l, r);
                        Ok(self.int_val(res))
                    }
                    BinOp::BitXor => {
                        let res = self.builder.ins().bxor(l, r);
                        Ok(self.int_val(res))
                    }
                    BinOp::Shl | BinOp::Shr => {
                        // Match `baml_type::int::{shl, shr}`:
                        // - Negative shift count raises a runtime panic.
                        // - `shl(_, >= 64) == 0`.
                        // - `shr(x, >= 64) == if x < 0 { -1 } else { 0 }` (i.e. `x >> 63`).
                        let is_neg = self.builder.ins().icmp_imm_s(IntCC::SignedLessThan, r, 0);
                        let neg_bb = self.builder.create_block();
                        let non_neg_bb = self.builder.create_block();
                        self.builder.set_cold_block(neg_bb);
                        self.builder
                            .ins()
                            .brif(is_neg, neg_bb, &[], non_neg_bb, &[]);

                        self.builder.switch_to_block(neg_bb);
                        self.emit_throw_static_msg(RUNTIME_PANIC_NEG_SHIFT, unwind);

                        self.builder.switch_to_block(non_neg_bb);
                        let in_range =
                            self.builder
                                .ins()
                                .icmp_imm_u(IntCC::UnsignedLessThan, r, 64);
                        let shift_bb = self.builder.create_block();
                        let sat_bb = self.builder.create_block();
                        let merge_bb = self.builder.create_block();
                        self.builder.append_block_param(merge_bb, types::I64);
                        self.builder
                            .ins()
                            .brif(in_range, shift_bb, &[], sat_bb, &[]);

                        self.builder.switch_to_block(shift_bb);
                        let shifted = if op == BinOp::Shl {
                            self.builder.ins().ishl(l, r)
                        } else {
                            self.builder.ins().sshr(l, r)
                        };
                        self.builder.ins().jump(merge_bb, &[shifted.into()]);

                        self.builder.switch_to_block(sat_bb);
                        let sat = if op == BinOp::Shl {
                            self.builder.ins().iconst(types::I64, 0)
                        } else {
                            self.builder.ins().sshr_imm_s(l, 63)
                        };
                        self.builder.ins().jump(merge_bb, &[sat.into()]);

                        self.builder.switch_to_block(merge_bb);
                        let res = self.builder.block_params(merge_bb)[0];
                        Ok(self.int_val(res))
                    }
                    BinOp::Div | BinOp::Mod => {
                        let is_zero = self.builder.ins().icmp_imm_s(IntCC::Equal, r, 0);
                        let zero_bb = self.builder.create_block();
                        let nonzero_bb = self.builder.create_block();
                        self.builder.set_cold_block(zero_bb);
                        self.builder
                            .ins()
                            .brif(is_zero, zero_bb, &[], nonzero_bb, &[]);

                        self.builder.switch_to_block(zero_bb);
                        self.emit_throw_static_msg(RUNTIME_PANIC_DIV_BY_ZERO, unwind);

                        self.builder.switch_to_block(nonzero_bb);
                        // Guard against `i64::MIN / -1` trapping on x86_64.
                        let is_min = self.builder.ins().icmp_imm_s(IntCC::Equal, l, i64::MIN);
                        let is_neg1 = self.builder.ins().icmp_imm_s(IntCC::Equal, r, -1);
                        let is_ovf = self.builder.ins().band(is_min, is_neg1);
                        let ovf_bb = self.builder.create_block();
                        let normal_bb = self.builder.create_block();
                        let merge_bb = self.builder.create_block();
                        self.builder.set_cold_block(ovf_bb);
                        self.builder.append_block_param(merge_bb, types::I64);
                        self.builder.ins().brif(is_ovf, ovf_bb, &[], normal_bb, &[]);

                        self.builder.switch_to_block(ovf_bb);
                        let ovf_res = if op == BinOp::Div {
                            self.builder.ins().iconst(types::I64, i64::MIN)
                        } else {
                            self.builder.ins().iconst(types::I64, 0)
                        };
                        self.builder.ins().jump(merge_bb, &[ovf_res.into()]);

                        self.builder.switch_to_block(normal_bb);
                        let norm_res = if op == BinOp::Div {
                            self.builder.ins().sdiv(l, r)
                        } else {
                            self.builder.ins().srem(l, r)
                        };
                        self.builder.ins().jump(merge_bb, &[norm_res.into()]);

                        self.builder.switch_to_block(merge_bb);
                        let res = self.builder.block_params(merge_bb)[0];
                        Ok(self.int_val(res))
                    }
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let cc = match op {
                            BinOp::Eq => IntCC::Equal,
                            BinOp::Ne => IntCC::NotEqual,
                            BinOp::Lt => IntCC::SignedLessThan,
                            BinOp::Le => IntCC::SignedLessThanOrEqual,
                            BinOp::Gt => IntCC::SignedGreaterThan,
                            BinOp::Ge => IntCC::SignedGreaterThanOrEqual,
                            _ => unreachable!(),
                        };
                        let cmp = self.builder.ins().icmp(cc, l, r);
                        Ok(self.bool_val(cmp))
                    }
                }
            }
            OperandKind::Float => {
                let (_, lp) = self.unpack_val(lv);
                let (_, rp) = self.unpack_val(rv);
                let l = self
                    .builder
                    .ins()
                    .bitcast(types::F64, MemFlagsData::new(), lp);
                let r = self
                    .builder
                    .ins()
                    .bitcast(types::F64, MemFlagsData::new(), rp);
                match op {
                    BinOp::Add => {
                        let res = self.builder.ins().fadd(l, r);
                        Ok(self.float_val(res))
                    }
                    BinOp::Sub => {
                        let res = self.builder.ins().fsub(l, r);
                        Ok(self.float_val(res))
                    }
                    BinOp::Mul => {
                        let res = self.builder.ins().fmul(l, r);
                        Ok(self.float_val(res))
                    }
                    BinOp::Div => {
                        let res = self.builder.ins().fdiv(l, r);
                        Ok(self.float_val(res))
                    }
                    BinOp::Mod => {
                        let fref = self.func_ref(self.symbols.runtime.fmod.call_target());
                        let call = self.builder.ins().call(fref, &[l, r]);
                        let rem = self.builder.inst_results(call)[0];
                        Ok(self.float_val(rem))
                    }
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let cc = match op {
                            BinOp::Eq => FloatCC::Equal,
                            BinOp::Ne => FloatCC::NotEqual,
                            BinOp::Lt => FloatCC::LessThan,
                            BinOp::Le => FloatCC::LessThanOrEqual,
                            BinOp::Gt => FloatCC::GreaterThan,
                            BinOp::Ge => FloatCC::GreaterThanOrEqual,
                            _ => unreachable!(),
                        };
                        let cmp = self.builder.ins().fcmp(cc, l, r);
                        Ok(self.bool_val(cmp))
                    }
                    _ => Err(self.unsupported("BinaryOp(Float)", format!("{op:?}"))),
                }
            }
            OperandKind::Bool => {
                let (_, l) = self.unpack_val(lv);
                let (_, r) = self.unpack_val(rv);
                let lb = self.builder.ins().icmp_imm_s(IntCC::NotEqual, l, 0);
                let rb = self.builder.ins().icmp_imm_s(IntCC::NotEqual, r, 0);
                let cmp = match op {
                    BinOp::Eq => self.builder.ins().icmp(IntCC::Equal, lb, rb),
                    BinOp::Ne => self.builder.ins().icmp(IntCC::NotEqual, lb, rb),
                    _ => return Err(self.unsupported("BinaryOp(Bool)", format!("{op:?}"))),
                };
                Ok(self.bool_val(cmp))
            }
            OperandKind::String => {
                let (lh, lp) = self.unpack_val(lv);
                let (rh, rp) = self.unpack_val(rv);
                match op {
                    BinOp::Add => {
                        let m = self.mutator();
                        Ok(self.call_rt_out(
                            self.symbols.runtime.string_concat.call_target(),
                            &[m, lh, lp, rh, rp],
                        ))
                    }
                    BinOp::Eq => {
                        let fref = self.func_ref(self.symbols.runtime.string_eq.call_target());
                        let call = self.builder.ins().call(fref, &[lh, lp, rh, rp]);
                        let eq = self.builder.inst_results(call)[0];
                        Ok(self.bool_val(eq))
                    }
                    BinOp::Ne => {
                        let fref = self.func_ref(self.symbols.runtime.string_eq.call_target());
                        let call = self.builder.ins().call(fref, &[lh, lp, rh, rp]);
                        let eq = self.builder.inst_results(call)[0];
                        let ne = self.builder.ins().icmp_imm_s(IntCC::Equal, eq, 0);
                        Ok(self.bool_val(ne))
                    }
                    _ => Err(self.unsupported("BinaryOp(String)", format!("{op:?}"))),
                }
            }
            OperandKind::Bigint => Err(self.unsupported("BinaryOp(Bigint)", format!("{op:?}"))),
        }
    }

    fn lower_unary(
        &mut self,
        op: UnaryOp,
        operand: &Operand,
        unwind: Option<BlockId>,
    ) -> Result<ir::Value, UnsupportedMir> {
        let v = self.lower_operand(operand, unwind)?;
        let (h, p) = self.unpack_val(v);
        match op {
            UnaryOp::Not => {
                let inv = self.builder.ins().icmp_imm_s(IntCC::Equal, p, 0);
                Ok(self.bool_val(inv))
            }
            UnaryOp::Neg(OperandKind::Int) => {
                let neg = self.builder.ins().ineg(p);
                Ok(self.int_val(neg))
            }
            UnaryOp::Neg(OperandKind::Float) => {
                let f = self
                    .builder
                    .ins()
                    .bitcast(types::F64, MemFlagsData::new(), p);
                let neg = self.builder.ins().fneg(f);
                Ok(self.float_val(neg))
            }
            UnaryOp::Neg(other) => Err(self.unsupported("UnaryOp::Neg", format!("{other}"))),
            UnaryOp::Truthy => {
                // Match `baml_compiler2_mir/src/optimize/values.rs`:
                // - Null -> false
                // - Bool / Int -> payload != 0
                // - Float -> f != 0.0 (true for NaN, false for ±0.0)
                // - String / StringSlice -> byte_len != 0
                // - All other values -> true
                let tid = self
                    .builder
                    .ins()
                    .band_imm_u(h, i64::try_from(TYPE_ID_MASK).unwrap());
                let mem = MemFlagsData::trusted();

                let null_bb = self.builder.create_block();
                let chk_scalar_bb = self.builder.create_block();
                let scalar_bb = self.builder.create_block();
                let chk_float_bb = self.builder.create_block();
                let float_bb = self.builder.create_block();
                let chk_str_bb = self.builder.create_block();
                let str_bb = self.builder.create_block();
                let chk_slice_bb = self.builder.create_block();
                let slice_bb = self.builder.create_block();
                let other_bb = self.builder.create_block();
                let merge_bb = self.builder.create_block();
                self.builder.append_block_param(merge_bb, types::I8);

                let is_null =
                    self.builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::NULL));
                self.builder
                    .ins()
                    .brif(is_null, null_bb, &[], chk_scalar_bb, &[]);

                self.builder.switch_to_block(null_bb);
                let false_b = self.builder.ins().iconst(types::I8, 0);
                self.builder.ins().jump(merge_bb, &[false_b.into()]);

                self.builder.switch_to_block(chk_scalar_bb);
                let is_bool =
                    self.builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::BOOL));
                let is_int = self
                    .builder
                    .ins()
                    .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::INT));
                let is_scalar = self.builder.ins().bor(is_bool, is_int);
                self.builder
                    .ins()
                    .brif(is_scalar, scalar_bb, &[], chk_float_bb, &[]);

                self.builder.switch_to_block(scalar_bb);
                let pay_nz = self.builder.ins().icmp_imm_s(IntCC::NotEqual, p, 0);
                self.builder.ins().jump(merge_bb, &[pay_nz.into()]);

                self.builder.switch_to_block(chk_float_bb);
                let is_float =
                    self.builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::FLOAT));
                self.builder
                    .ins()
                    .brif(is_float, float_bb, &[], chk_str_bb, &[]);

                self.builder.switch_to_block(float_bb);
                let f = self
                    .builder
                    .ins()
                    .bitcast(types::F64, MemFlagsData::new(), p);
                let fzero = self.builder.ins().f64const(0.0);
                let f_nz = self.builder.ins().fcmp(FloatCC::NotEqual, f, fzero);
                self.builder.ins().jump(merge_bb, &[f_nz.into()]);

                self.builder.switch_to_block(chk_str_bb);
                let is_str =
                    self.builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::STRING));
                self.builder
                    .ins()
                    .brif(is_str, str_bb, &[], chk_slice_bb, &[]);

                self.builder.switch_to_block(str_bb);
                let slen = self.builder.ins().load(
                    types::I64,
                    mem,
                    p,
                    i32::try_from(STRING_BYTE_LEN_OFFSET).unwrap(),
                );
                let slen_nz = self.builder.ins().icmp_imm_s(IntCC::NotEqual, slen, 0);
                self.builder.ins().jump(merge_bb, &[slen_nz.into()]);

                self.builder.switch_to_block(chk_slice_bb);
                let is_slice =
                    self.builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::STRING_SLICE));
                self.builder
                    .ins()
                    .brif(is_slice, slice_bb, &[], other_bb, &[]);

                self.builder.switch_to_block(slice_bb);
                let sllen = self.builder.ins().load(
                    types::I64,
                    mem,
                    p,
                    i32::try_from(STRING_SLICE_BYTE_LEN_OFFSET).unwrap(),
                );
                let sllen_nz = self.builder.ins().icmp_imm_s(IntCC::NotEqual, sllen, 0);
                self.builder.ins().jump(merge_bb, &[sllen_nz.into()]);

                self.builder.switch_to_block(other_bb);
                let true_b = self.builder.ins().iconst(types::I8, 1);
                self.builder.ins().jump(merge_bb, &[true_b.into()]);

                self.builder.switch_to_block(merge_bb);
                let final_b = self.builder.block_params(merge_bb)[0];
                Ok(self.bool_val(final_b))
            }
        }
    }

    fn emit_tuple_bounds_check(
        &mut self,
        base_ptr: ir::Value,
        idx_i64: ir::Value,
        unwind: Option<BlockId>,
    ) {
        let len = self.builder.ins().load(
            types::I64,
            MemFlagsData::trusted(),
            base_ptr,
            i32::try_from(TUPLE_LEN_OFFSET).unwrap(),
        );
        let in_bounds = self
            .builder
            .ins()
            .icmp(IntCC::UnsignedLessThan, idx_i64, len);
        let ok_bb = self.builder.create_block();
        let oob_bb = self.builder.create_block();
        self.builder.set_cold_block(oob_bb);
        self.builder.ins().brif(in_bounds, ok_bb, &[], oob_bb, &[]);

        self.builder.switch_to_block(oob_bb);
        self.emit_throw_static_msg(RUNTIME_PANIC_TUPLE_OOB, unwind);

        self.builder.switch_to_block(ok_bb);
    }

    fn emit_throw_static_msg(&mut self, msg: &str, unwind: Option<BlockId>) {
        // Every built-in panic message is registered in `reach::analyze`.
        let idx = *self
            .reach
            .string_map
            .get(msg)
            .expect("runtime panic message must be interned in reach::analyze");
        let s_ptr = self.data_addr(self.symbols.string_data[idx]);
        let data_ptr = self
            .builder
            .ins()
            .iadd_imm_s(s_ptr, i64::try_from(STRING_DATA_OFFSET).unwrap());
        let len_v = self
            .builder
            .ins()
            .iconst(types::I64, i64::try_from(msg.len()).unwrap());
        let m = self.mutator();
        let fref = self.func_ref(self.symbols.runtime.panic.call_target());
        let _ = self.builder.ins().call(fref, &[m, data_ptr, len_v]);
        self.emit_unwind_transfer(unwind);
    }

    /// Computes the `baml_type::typetag::*` `i64` tag of any runtime `Value`.
    fn emit_type_tag_i64(&mut self, val: ir::Value) -> ir::Value {
        let (hdr, ptr) = self.unpack_val(val);
        let tid = self
            .builder
            .ins()
            .band_imm_u(hdr, i64::try_from(TYPE_ID_MASK).unwrap());

        let inst_bb = self.builder.create_block();
        let other_bb = self.builder.create_block();
        let merge_bb = self.builder.create_block();
        self.builder.append_block_param(merge_bb, types::I64);

        let is_inst = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::INSTANCE));
        self.builder
            .ins()
            .brif(is_inst, inst_bb, &[], other_bb, &[]);

        // INSTANCE: read `class.header` bits 32..58 (`TypeDefId.raw()`) + CLASS_BASE.
        self.builder.switch_to_block(inst_bb);
        let mem = MemFlagsData::trusted();
        let cls_ptr = self.builder.ins().load(
            types::I64,
            mem,
            ptr,
            i32::try_from(INSTANCE_CLASS_OFFSET).unwrap(),
        );
        let cls_hdr = self.builder.ins().load(
            types::I64,
            mem,
            cls_ptr,
            i32::try_from(CLASS_HEADER_OFFSET).unwrap(),
        );
        let shifted = self
            .builder
            .ins()
            .ushr_imm_u(cls_hdr, i64::from(HEADER_PAYLOAD_SHIFT));
        let def_id = self
            .builder
            .ins()
            .band_imm_u(shifted, i64::try_from(HEADER_PAYLOAD_MASK).unwrap());
        let cls_tag = self.builder.ins().iadd_imm_s(def_id, typetag::CLASS_BASE);
        self.builder.ins().jump(merge_bb, &[cls_tag.into()]);

        // Non-instance: map runtime `tag::*` -> `baml_type::typetag::*`.
        self.builder.switch_to_block(other_bb);
        let mut res = self.builder.ins().iconst(types::I64, typetag::UNKNOWN);
        let pairs: &[(u32, i64)] = &[
            (tag::INT, typetag::INT),
            (tag::STRING, typetag::STRING),
            (tag::STRING_SLICE, typetag::STRING),
            (tag::BOOL, typetag::BOOL),
            (tag::NULL, typetag::NULL),
            (tag::FLOAT, typetag::FLOAT),
            (tag::ENUM_VARIANT, typetag::ENUM),
            (tag::ARRAY, typetag::LIST),
            (tag::MAP, typetag::MAP),
            (tag::CLOSURE, typetag::FUNCTION),
            (tag::BOUND_METHOD, typetag::FUNCTION),
            (tag::RAW_FUNCTION, typetag::FUNCTION),
            (tag::REALIZED_FUNCTION, typetag::FUNCTION),
            (tag::HOST_CLOSURE, typetag::FUNCTION),
            (tag::FUTURE, typetag::FUTURE),
            (tag::TYPE, typetag::TYPE),
            (tag::BYTES, typetag::UINT8ARRAY),
            (tag::BIGINT, typetag::BIGINT),
            (tag::TUPLE, typetag::TUPLE),
        ];
        for &(rt_tag, mir_tag) in pairs {
            let m = self
                .builder
                .ins()
                .icmp_imm_s(IntCC::Equal, tid, i64::from(rt_tag));
            let c = self.builder.ins().iconst(types::I64, mir_tag);
            res = self.builder.ins().select(m, c, res);
        }
        self.builder.ins().jump(merge_bb, &[res.into()]);

        self.builder.switch_to_block(merge_bb);
        self.builder.block_params(merge_bb)[0]
    }

    fn emit_is_panic_bool(&mut self, val: ir::Value) -> ir::Value {
        let (hdr, ptr) = self.unpack_val(val);
        let tid = self
            .builder
            .ins()
            .band_imm_u(hdr, i64::try_from(TYPE_ID_MASK).unwrap());
        let is_heap = self.builder.ins().icmp_imm_u(
            IntCC::UnsignedGreaterThanOrEqual,
            tid,
            i64::from(tag::FIRST_HEAP_TAG),
        );

        let check_bb = self.builder.create_block();
        let false_bb = self.builder.create_block();
        let merge_bb = self.builder.create_block();
        self.builder.append_block_param(merge_bb, types::I8);
        self.builder
            .ins()
            .brif(is_heap, check_bb, &[], false_bb, &[]);

        self.builder.switch_to_block(check_bb);
        let obj_hdr = self
            .builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), ptr, 0);
        #[allow(clippy::cast_possible_wrap)]
        let masked = self.builder.ins().band_imm_u(obj_hdr, PANIC_BIT as i64);
        let bit_set = self.builder.ins().icmp_imm_s(IntCC::NotEqual, masked, 0);
        self.builder.ins().jump(merge_bb, &[bit_set.into()]);

        self.builder.switch_to_block(false_bb);
        let z = self.builder.ins().iconst(types::I8, 0);
        self.builder.ins().jump(merge_bb, &[z.into()]);

        self.builder.switch_to_block(merge_bb);
        self.builder.block_params(merge_bb)[0]
    }

    /// Materializes a [`TyTemplate`] into a runtime `Value` (`tag::TYPE`).
    ///
    /// Resolves direct `TyTemplate::TypeArgRef(slot)` from the current frame's
    /// `type_arg_vars[slot]` and static ground templates from `.rodata`, while
    /// rejecting compound templates containing nested `TypeArgRef`s (which would
    /// require dynamic `TypeObject` allocation).
    fn eval_ty_template_val(
        &mut self,
        tmpl: &TyTemplate,
        construct: &str,
    ) -> Result<ir::Value, UnsupportedMir> {
        if let TyTemplate::TypeArgRef(slot) = tmpl {
            let idx = *slot as usize;
            let Some(&var) = self.type_arg_vars.get(idx) else {
                return Err(self.unsupported(
                    construct,
                    format!(
                        "TypeArgRef({idx}) out of bounds for frame type_arity {}",
                        self.type_arg_vars.len()
                    ),
                ));
            };
            return Ok(self.builder.use_var(var));
        }
        if template_contains_type_arg_ref(tmpl) {
            return Err(self.unsupported(
                construct,
                "compound runtime generic TyTemplate containing TypeArgRef not yet supported in AOT",
            ));
        }
        let key = template_to_type_key(self.program, tmpl);
        let ptr = self.data_addr(self.symbols.type_data[self.reach.type_index(&key)]);
        Ok(self.ptr_val(tag::TYPE, ptr))
    }

    fn emit_type_test_bool(
        &mut self,
        val: ir::Value,
        test: &TypeTest,
    ) -> Result<ir::Value, UnsupportedMir> {
        let ty_ptr = match test {
            TypeTest::Class { class, args } => {
                for a in args {
                    if template_contains_type_arg_ref(a) {
                        return Err(self.unsupported(
                            "TypeTest::Class",
                            "runtime generic TypeArgRef in class type test not yet supported in AOT",
                        ));
                    }
                }
                let key = TypeKey::Class(
                    *class,
                    args.iter()
                        .map(|a| template_to_type_key(self.program, a))
                        .collect(),
                );
                self.data_addr(self.symbols.type_data[self.reach.type_index(&key)])
            }
            TypeTest::Enum(id) => {
                let key = TypeKey::Enum(*id);
                self.data_addr(self.symbols.type_data[self.reach.type_index(&key)])
            }
            TypeTest::Template(tmpl) => {
                let ty_val = self.eval_ty_template_val(tmpl, "TypeTest::Template")?;
                self.unpack_val(ty_val).1
            }
        };
        let (vh, vp) = self.unpack_val(val);
        let m = self.mutator();
        let fref = self.func_ref(self.symbols.runtime.is_type.call_target());
        let call = self.builder.ins().call(fref, &[m, vh, vp, ty_ptr]);
        Ok(self.builder.inst_results(call)[0])
    }

    fn emit_len_i64(&mut self, val: ir::Value) -> ir::Value {
        let (hdr, ptr) = self.unpack_val(val);
        let tid = self
            .builder
            .ins()
            .band_imm_u(hdr, i64::try_from(TYPE_ID_MASK).unwrap());
        let mem = MemFlagsData::trusted();

        let arr_bb = self.builder.create_block();
        let map_check_bb = self.builder.create_block();
        let map_bb = self.builder.create_block();
        let tup_check_bb = self.builder.create_block();
        let tup_bb = self.builder.create_block();
        let bytes_check_bb = self.builder.create_block();
        let bytes_bb = self.builder.create_block();
        let str_bb = self.builder.create_block();
        let merge_bb = self.builder.create_block();
        self.builder.append_block_param(merge_bb, types::I64);

        let is_arr = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::ARRAY));
        self.builder
            .ins()
            .brif(is_arr, arr_bb, &[], map_check_bb, &[]);

        self.builder.switch_to_block(arr_bb);
        let l = self.builder.ins().load(
            types::I64,
            mem,
            ptr,
            i32::try_from(ARRAY_LEN_OFFSET).unwrap(),
        );
        self.builder.ins().jump(merge_bb, &[l.into()]);

        self.builder.switch_to_block(map_check_bb);
        let is_map = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::MAP));
        self.builder
            .ins()
            .brif(is_map, map_bb, &[], tup_check_bb, &[]);

        self.builder.switch_to_block(map_bb);
        let l =
            self.builder
                .ins()
                .load(types::I64, mem, ptr, i32::try_from(MAP_LEN_OFFSET).unwrap());
        self.builder.ins().jump(merge_bb, &[l.into()]);

        self.builder.switch_to_block(tup_check_bb);
        let is_tup = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::TUPLE));
        self.builder
            .ins()
            .brif(is_tup, tup_bb, &[], bytes_check_bb, &[]);

        self.builder.switch_to_block(tup_bb);
        let l = self.builder.ins().load(
            types::I64,
            mem,
            ptr,
            i32::try_from(TUPLE_LEN_OFFSET).unwrap(),
        );
        self.builder.ins().jump(merge_bb, &[l.into()]);

        self.builder.switch_to_block(bytes_check_bb);
        let is_bytes = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::BYTES));
        self.builder
            .ins()
            .brif(is_bytes, bytes_bb, &[], str_bb, &[]);

        self.builder.switch_to_block(bytes_bb);
        let l = self.builder.ins().load(
            types::I64,
            mem,
            ptr,
            i32::try_from(BYTES_LEN_OFFSET).unwrap(),
        );
        self.builder.ins().jump(merge_bb, &[l.into()]);

        self.builder.switch_to_block(str_bb);
        let fref = self.func_ref(self.symbols.runtime.string_len.call_target());
        let call = self.builder.ins().call(fref, &[hdr, ptr]);
        let slen = self.builder.inst_results(call)[0];
        self.builder.ins().jump(merge_bb, &[slen.into()]);

        self.builder.switch_to_block(merge_bb);
        self.builder.block_params(merge_bb)[0]
    }

    fn lower_terminator(
        &mut self,
        term: &Terminator,
        block_unwind: Option<BlockId>,
    ) -> Result<(), UnsupportedMir> {
        match term {
            Terminator::Goto { target } => {
                self.builder.ins().jump(self.blocks[target.0], &[]);
            }
            Terminator::Branch {
                condition,
                then_block,
                else_block,
            } => {
                let cond_val = self.lower_operand(condition, block_unwind)?;
                let (_, pay) = self.unpack_val(cond_val);
                let is_true = self.builder.ins().icmp_imm_s(IntCC::NotEqual, pay, 0);
                self.builder.ins().brif(
                    is_true,
                    self.blocks[then_block.0],
                    &[],
                    self.blocks[else_block.0],
                    &[],
                );
            }
            Terminator::NarrowBind {
                source,
                test,
                destination,
                then_block,
                else_block,
            } => {
                let src_val = self.lower_operand(source, block_unwind)?;
                let matched = self.emit_type_test_bool(src_val, test)?;
                let bind_bb = self.builder.create_block();
                self.builder
                    .ins()
                    .brif(matched, bind_bb, &[], self.blocks[else_block.0], &[]);

                self.builder.switch_to_block(bind_bb);
                self.builder
                    .def_var(self.local_vars[destination.0], src_val);
                self.builder.ins().jump(self.blocks[then_block.0], &[]);
            }
            Terminator::Switch {
                discriminant,
                arms,
                otherwise,
                ..
            } => {
                let disc_val = self.lower_operand(discriminant, block_unwind)?;
                let (_, disc_i64) = self.unpack_val(disc_val);

                for &(key, target_bb) in arms {
                    let key_i64 = match key {
                        SwitchKey::Int(n) => n,
                        SwitchKey::Class(tid) => typetag::CLASS_BASE + i64::from(tid.raw()),
                    };
                    let eq = self
                        .builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, disc_i64, key_i64);
                    let next_bb = self.builder.create_block();
                    self.builder
                        .ins()
                        .brif(eq, self.blocks[target_bb.0], &[], next_bb, &[]);
                    self.builder.switch_to_block(next_bb);
                }
                self.builder.ins().jump(self.blocks[otherwise.0], &[]);
            }
            Terminator::Return => {
                let ret_val = self.builder.use_var(self.local_vars[0]);
                match self.spec.ret_abi {
                    CallValAbi::Boxed => {
                        let (rh, rp) = self.unpack_val(ret_val);
                        self.builder.ins().return_(&[rh, rp]);
                    }
                    CallValAbi::Int => {
                        let (_, rp) = self.unpack_val(ret_val);
                        self.builder.ins().return_(&[rp]);
                    }
                    CallValAbi::Float => {
                        let (_, rp) = self.unpack_val(ret_val);
                        let f = self
                            .builder
                            .ins()
                            .bitcast(types::F64, MemFlagsData::new(), rp);
                        self.builder.ins().return_(&[f]);
                    }
                    CallValAbi::Bool => {
                        let (_, rp) = self.unpack_val(ret_val);
                        let b = self.builder.ins().ireduce(types::I8, rp);
                        self.builder.ins().return_(&[b]);
                    }
                }
            }
            Terminator::Unreachable => {
                self.builder.ins().trap(ir::TrapCode::unwrap_user(2));
            }
            Terminator::Throw { value } => {
                let val = self.lower_operand(value, block_unwind)?;
                let (vh, vp) = self.unpack_val(val);
                let m = self.mutator();
                let fref = self.func_ref(self.symbols.runtime.throw.call_target());
                let _ = self.builder.ins().call(fref, &[m, vh, vp]);
                self.emit_unwind_transfer(block_unwind);
            }
            Terminator::Rethrow { value, context } => {
                let val = self.lower_operand(value, block_unwind)?;
                let ctx = self.lower_operand(context, block_unwind)?;
                let (vh, vp) = self.unpack_val(val);
                let (ch, cp) = self.unpack_val(ctx);
                let m = self.mutator();
                let fref = self.func_ref(self.symbols.runtime.rethrow.call_target());
                let _ = self.builder.ins().call(fref, &[m, vh, vp, ch, cp]);
                self.emit_unwind_transfer(block_unwind);
            }
            Terminator::Call {
                has_trace,
                callee,
                args,
                ntypeargs,
                destination,
                target,
                unwind,
            } => {
                let eff_unwind = (*unwind).or(block_unwind);
                let effective_len = args.len().saturating_sub(usize::from(*has_trace));
                let type_arg_ops = &args[..(*ntypeargs).min(effective_len)];
                let value_arg_ops = &args[(*ntypeargs).min(effective_len)..effective_len];
                let tail_ctx = eff_unwind.is_none().then_some((destination, *target));

                let maybe_res = match callee {
                    Operand::Constant(Constant::GenericFunction {
                        func: fid,
                        type_args,
                    }) => {
                        let type_vals = if type_arg_ops.is_empty() && !type_args.is_empty() {
                            let mut vals = Vec::with_capacity(type_args.len());
                            for ta in type_args {
                                let key = realized_ty_to_type_key(self.program, ta);
                                let tptr = self
                                    .data_addr(self.symbols.type_data[self.reach.type_index(&key)]);
                                vals.push(self.ptr_val(tag::TYPE, tptr));
                            }
                            vals
                        } else {
                            let mut vals = Vec::with_capacity(type_arg_ops.len());
                            for op in type_arg_ops {
                                vals.push(self.lower_operand(op, eff_unwind)?);
                            }
                            vals
                        };
                        self.lower_direct_call(
                            *fid,
                            &type_vals,
                            value_arg_ops,
                            eff_unwind,
                            tail_ctx,
                        )?
                    }
                    Operand::Constant(
                        Constant::Function(fid) | Constant::GlobalInitializer(fid),
                    ) => {
                        let mut type_vals = Vec::with_capacity(type_arg_ops.len());
                        for op in type_arg_ops {
                            type_vals.push(self.lower_operand(op, eff_unwind)?);
                        }
                        self.lower_direct_call(
                            *fid,
                            &type_vals,
                            value_arg_ops,
                            eff_unwind,
                            tail_ctx,
                        )?
                    }
                    other => {
                        if !type_arg_ops.is_empty() {
                            return Err(self.unsupported(
                                "Terminator::Call",
                                "indirect calls with runtime type arguments are not yet supported in AOT",
                            ));
                        }
                        let callee_val = self.lower_operand(other, eff_unwind)?;
                        Some(self.lower_indirect_call(callee_val, value_arg_ops, eff_unwind)?)
                    }
                };
                if let Some(res) = maybe_res {
                    self.write_place(destination, res, eff_unwind)?;
                    self.builder.ins().jump(self.blocks[target.0], &[]);
                }
            }
            Terminator::CallValue {
                has_trace,
                layout,
                callee,
                args,
                destination,
                target,
                unwind,
                ..
            } => {
                if layout.0.iter().any(Option::is_some) {
                    return Err(self.unsupported(
                        "Terminator::CallValue",
                        "named/optional keyword CallLayout on indirect call not yet supported in AOT",
                    ));
                }
                let eff_unwind = (*unwind).or(block_unwind);
                let effective_len = args.len().saturating_sub(usize::from(*has_trace));
                let value_arg_ops = &args[..effective_len];
                let callee_val = self.lower_operand(callee, eff_unwind)?;
                let res = self.lower_indirect_call(callee_val, value_arg_ops, eff_unwind)?;
                self.write_place(destination, res, eff_unwind)?;
                self.builder.ins().jump(self.blocks[target.0], &[]);
            }
            Terminator::VirtualCall {
                has_trace,
                layout,
                iface,
                method,
                args,
                ntypeargs,
                self_arg,
                destination,
                target,
                unwind,
                ..
            } => {
                if layout.0.iter().any(Option::is_some) {
                    return Err(self.unsupported(
                        "Terminator::VirtualCall",
                        "named/optional keyword CallLayout on virtual call not yet supported in AOT",
                    ));
                }
                if *ntypeargs > 0 {
                    return Err(self.unsupported(
                        "Terminator::VirtualCall",
                        "virtual calls with runtime type arguments are not yet supported in AOT",
                    ));
                }
                let eff_unwind = (*unwind).or(block_unwind);
                let effective_len = args.len().saturating_sub(usize::from(*has_trace));
                let value_arg_ops = &args[..effective_len];

                let mut eval_args = Vec::with_capacity(value_arg_ops.len());
                for op in value_arg_ops {
                    eval_args.push(self.lower_operand(op, eff_unwind)?);
                }

                let method_idx = self.resolve_interface_method_index(iface.name, method)?;
                let recv = *eval_args.get(*self_arg).ok_or_else(|| {
                    self.unsupported(
                        "Terminator::VirtualCall",
                        format!(
                            "self_arg {self_arg} out of bounds for {} args",
                            eval_args.len()
                        ),
                    )
                })?;

                let extra_args: Vec<ir::Value> = eval_args
                    .iter()
                    .enumerate()
                    .filter(|&(i, _)| i != *self_arg)
                    .map(|(_, &v)| v)
                    .collect();

                let extra_argc = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::try_from(extra_args.len()).unwrap());
                let extra_ptr = if extra_args.is_empty() {
                    self.builder.ins().iconst(types::I64, 0)
                } else {
                    let slot = self.alloc_value_array_slot(extra_args.len());
                    let base = self.builder.ins().stack_addr(types::I64, slot, 0);
                    for (i, &av) in extra_args.iter().enumerate() {
                        self.store_value_at(base, i32::try_from(i * VALUE_SIZE).unwrap(), av);
                    }
                    base
                };

                let (rh, rp) = self.unpack_val(recv);
                let iface_ptr = self.data_addr(self.symbols.interface_data[&iface.name]);
                let midx_val = self.builder.ins().iconst(types::I32, i64::from(method_idx));
                let m = self.mutator();
                let res = self.call_rt_out(
                    self.symbols.runtime.virtual_call.call_target(),
                    &[m, rh, rp, iface_ptr, midx_val, extra_ptr, extra_argc],
                );
                self.emit_exception_check(eff_unwind);
                self.write_place(destination, res, eff_unwind)?;
                self.builder.ins().jump(self.blocks[target.0], &[]);
            }
            Terminator::Spawn { .. } => {
                return Err(
                    self.unsupported("Terminator::Spawn", "async spawn not yet supported in AOT")
                );
            }
            Terminator::Await { .. } => {
                return Err(
                    self.unsupported("Terminator::Await", "async await not yet supported in AOT")
                );
            }
            Terminator::AwaitAny { .. } => {
                return Err(self.unsupported(
                    "Terminator::AwaitAny",
                    "async await_any not yet supported in AOT",
                ));
            }
        }
        Ok(())
    }

    fn resolve_interface_method_index(
        &self,
        iface_id: TypeDefId,
        method: &str,
    ) -> Result<u32, UnsupportedMir> {
        let (_, td) = self.program.type_def(iface_id);
        let LocalTypeDecl::Interface(decl) = &td.decl else {
            return Err(self.unsupported(
                "Terminator::VirtualCall",
                format!("TypeDefId({}) is not an interface", iface_id.raw()),
            ));
        };
        decl.methods
            .iter()
            .position(|m| m.name.as_str() == method)
            .map(|idx| u32::try_from(idx).expect("method index fits u32"))
            .ok_or_else(|| {
                self.unsupported(
                    "Terminator::VirtualCall",
                    format!("method `{method}` not found on interface `{}`", td.name),
                )
            })
    }

    fn block_trivially_returns(&self, mut bb_id: BlockId) -> bool {
        for _ in 0..8 {
            let bb = &self.body.blocks[bb_id.0];
            if bb.unwind.is_some()
                || !bb
                    .statements
                    .iter()
                    .all(|s| matches!(s.kind, StatementKind::Nop | StatementKind::Drop(_)))
            {
                return false;
            }
            match bb.terminator {
                Some(Terminator::Return) => return true,
                Some(Terminator::Goto { target }) => bb_id = target,
                _ => return false,
            }
        }
        false
    }

    fn block_copies_to_ret_and_returns(&self, bb_id: BlockId, src: Local) -> bool {
        let bb = &self.body.blocks[bb_id.0];
        if bb.unwind.is_some() {
            return false;
        }
        let mut copied = false;
        for stmt in &bb.statements {
            match &stmt.kind {
                StatementKind::Nop | StatementKind::Drop(_) => {}
                StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value:
                        Rvalue::Use(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))),
                } if !copied && *l == src => {
                    copied = true;
                }
                _ => return false,
            }
        }
        if !copied {
            return false;
        }
        match bb.terminator {
            Some(Terminator::Return) => true,
            Some(Terminator::Goto { target }) => self.block_trivially_returns(target),
            _ => false,
        }
    }

    /// Returns `true` when a direct bytecode call in `Terminator::Call` can be
    /// lowered to Cranelift `return_call` (true tail position, matching return
    /// ABI, no unwind handler, and zero incoming-args frame resize so GC stack
    /// walking's `fp + 2 * WORD_SIZE == caller_sp` invariant holds).
    fn is_eligible_tail_call(
        &self,
        callee_spec: &CompiledFuncSpec,
        destination: &Place,
        target: BlockId,
        eff_unwind: Option<BlockId>,
    ) -> bool {
        if eff_unwind.is_some()
            || callee_spec.ret_abi != self.spec.ret_abi
            || self.body.locals.is_empty()
            || self.body.locals[0].is_captured
        {
            return false;
        }
        if self.spec.id != callee_spec.id
            && !(self.spec.fits_in_tail_call_regs() && callee_spec.fits_in_tail_call_regs())
        {
            return false;
        }
        match destination {
            Place::Local(Local(0)) => self.block_trivially_returns(target),
            Place::Local(tmp) if !self.body.locals[tmp.0].is_captured => {
                self.block_copies_to_ret_and_returns(target, *tmp)
            }
            _ => false,
        }
    }

    /// Lowers a direct `Terminator::Call`. Returns `Ok(None)` if lowered via
    /// `return_call` (which terminates the current block).
    fn lower_direct_call(
        &mut self,
        fid: FuncId,
        type_arg_vals: &[ir::Value],
        value_arg_ops: &[Operand],
        unwind: Option<BlockId>,
        tail_ctx: Option<(&Place, BlockId)>,
    ) -> Result<Option<ir::Value>, UnsupportedMir> {
        let (_, lf) = self.program.func(fid);
        match &lf.body.kind {
            MirFunctionKind::Bytecode(_) => {
                let cfid = self.reach.compiled_func_id(fid).ok_or_else(|| {
                    self.unsupported(
                        "Terminator::Call",
                        format!("callee FuncId({}) missing from reachable set", fid.raw()),
                    )
                })?;
                let callee_spec = &self.reach.funcs[cfid.as_usize()];
                let mut eval_args = Vec::with_capacity(value_arg_ops.len());
                for op in value_arg_ops {
                    eval_args.push(self.lower_operand(op, unwind)?);
                }
                let mut call_args = Vec::with_capacity(
                    usize::from(callee_spec.is_closure)
                        + (callee_spec.type_arity + callee_spec.arity) * 2,
                );
                if callee_spec.is_closure {
                    let zero = self.builder.ins().iconst(types::I64, 0);
                    call_args.push(zero);
                }
                if callee_spec.type_arity > 0 {
                    let unknown_ptr = self.data_addr(
                        self.symbols.type_data[self.reach.type_index(&TypeKey::Unknown)],
                    );
                    let unknown_ty = self.ptr_val(tag::TYPE, unknown_ptr);
                    for ti in 0..callee_spec.type_arity {
                        let tv = type_arg_vals.get(ti).copied().unwrap_or(unknown_ty);
                        let (th, tp) = self.unpack_val(tv);
                        call_args.push(th);
                        call_args.push(tp);
                    }
                }
                let omitted = self.omitted_val();
                for i in 0..callee_spec.arity {
                    match callee_spec.param_abis[i] {
                        CallValAbi::Boxed => {
                            let av = eval_args.get(i).copied().unwrap_or(omitted);
                            let (ah, ap) = self.unpack_val(av);
                            call_args.push(ah);
                            call_args.push(ap);
                        }
                        abi => {
                            let Some(&av) = eval_args.get(i) else {
                                return Err(self.unsupported(
                                    "Terminator::Call",
                                    format!(
                                        "omitted argument {i} for unboxed parameter of `{}`",
                                        callee_spec.display_name
                                    ),
                                ));
                            };
                            let (_, ap) = self.unpack_val(av);
                            match abi {
                                CallValAbi::Int => call_args.push(ap),
                                CallValAbi::Float => {
                                    let f = self.builder.ins().bitcast(
                                        types::F64,
                                        MemFlagsData::new(),
                                        ap,
                                    );
                                    call_args.push(f);
                                }
                                CallValAbi::Bool => {
                                    let b = self.builder.ins().ireduce(types::I8, ap);
                                    call_args.push(b);
                                }
                                CallValAbi::Boxed => unreachable!(),
                            }
                        }
                    }
                }
                let cl_id = self.symbols.internal_func_id(cfid);
                let fref = self.func_ref(cl_id);

                if let Some((dest, target)) = tail_ctx
                    && self.is_eligible_tail_call(callee_spec, dest, target, unwind)
                {
                    self.builder.ins().return_call(fref, &call_args);
                    return Ok(None);
                }

                let call = self.builder.ins().call(fref, &call_args);
                let res = match callee_spec.ret_abi {
                    CallValAbi::Boxed => {
                        let rh = self.builder.inst_results(call)[0];
                        let rp = self.builder.inst_results(call)[1];
                        self.pack_val(rh, rp)
                    }
                    CallValAbi::Int => {
                        let p = self.builder.inst_results(call)[0];
                        self.int_val(p)
                    }
                    CallValAbi::Float => {
                        let f = self.builder.inst_results(call)[0];
                        self.float_val(f)
                    }
                    CallValAbi::Bool => {
                        let b = self.builder.inst_results(call)[0];
                        self.bool_val(b)
                    }
                };
                if callee_spec.can_throw {
                    self.emit_exception_check(unwind);
                }
                Ok(Some(res))
            }
            MirFunctionKind::Builtin { native_key, .. } => {
                // If a stdlib builtin has a BAML `loop_form` counterpart (e.g. `Array.map`
                // when compiled at O0 without inlining), call that directly.
                if let Some(loop_fid) = lf.body.loop_form
                    && self.reach.compiled_func_id(loop_fid).is_some()
                {
                    return self.lower_direct_call(
                        loop_fid,
                        type_arg_vals,
                        value_arg_ops,
                        unwind,
                        tail_ctx,
                    );
                }
                let key = native_key.as_deref().unwrap_or("");
                self.lower_builtin_call(key, type_arg_vals, value_arg_ops, unwind)
                    .map(Some)
            }
        }
    }

    /// Dispatches an indirect `CallValue` over `RAW_FUNCTION`, `REALIZED_FUNCTION`,
    /// `CLOSURE`, or `BOUND_METHOD` through uniform C-ABI `TrampolineFn`s.
    fn lower_indirect_call(
        &mut self,
        callee_val: ir::Value,
        value_arg_ops: &[Operand],
        unwind: Option<BlockId>,
    ) -> Result<ir::Value, UnsupportedMir> {
        let mut eval_args = Vec::with_capacity(value_arg_ops.len());
        for op in value_arg_ops {
            eval_args.push(self.lower_operand(op, unwind)?);
        }

        let (ch, cp) = self.unpack_val(callee_val);
        let tid = self
            .builder
            .ins()
            .band_imm_u(ch, i64::try_from(TYPE_ID_MASK).unwrap());
        let mem = MemFlagsData::trusted();

        // Reserve a stack buffer big enough for `[prefix_arg, args...]` (max `eval_args.len() + 1`).
        let buf_slot = self.alloc_value_array_slot(eval_args.len() + 1);
        let buf_base = self.builder.ins().stack_addr(types::I64, buf_slot, 0);
        let out_slot = self.alloc_value_slot();
        let out_addr = self.builder.ins().stack_addr(types::I64, out_slot, 0);
        let sig_ref = self.trampoline_sig_ref();

        let clo_bb = self.builder.create_block();
        let bm_check_bb = self.builder.create_block();
        let bm_bb = self.builder.create_block();
        let raw_bb = self.builder.create_block();
        let done_bb = self.builder.create_block();

        let is_clo = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::CLOSURE));
        self.builder
            .ins()
            .brif(is_clo, clo_bb, &[], bm_check_bb, &[]);

        // CLOSURE: `args = [callee_val, eval_args...]`
        self.builder.switch_to_block(clo_bb);
        self.store_value_at(buf_base, 0, callee_val);
        for (i, &av) in eval_args.iter().enumerate() {
            self.store_value_at(buf_base, i32::try_from((i + 1) * VALUE_SIZE).unwrap(), av);
        }
        let clo_fn = self.builder.ins().load(
            types::I64,
            mem,
            cp,
            i32::try_from(CLOSURE_FN_PTR_OFFSET).unwrap(),
        );
        let clo_argc = self
            .builder
            .ins()
            .iconst(types::I64, i64::try_from(eval_args.len() + 1).unwrap());
        let m_clo = self.mutator();
        let _ = self.builder.ins().call_indirect(
            sig_ref,
            clo_fn,
            &[m_clo, buf_base, clo_argc, out_addr],
        );
        self.builder.ins().jump(done_bb, &[]);

        // BOUND_METHOD: `args = [bm.receiver, eval_args...]`
        self.builder.switch_to_block(bm_check_bb);
        let is_bm = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::BOUND_METHOD));
        self.builder.ins().brif(is_bm, bm_bb, &[], raw_bb, &[]);

        self.builder.switch_to_block(bm_bb);
        let recv = self.load_value_atomic(cp, i32::try_from(BOUND_METHOD_RECEIVER_OFFSET).unwrap());
        self.store_value_at(buf_base, 0, recv);
        for (i, &av) in eval_args.iter().enumerate() {
            self.store_value_at(buf_base, i32::try_from((i + 1) * VALUE_SIZE).unwrap(), av);
        }
        let bm_fn = self.builder.ins().load(
            types::I64,
            mem,
            cp,
            i32::try_from(BOUND_METHOD_FN_PTR_OFFSET).unwrap(),
        );
        let bm_argc = self
            .builder
            .ins()
            .iconst(types::I64, i64::try_from(eval_args.len() + 1).unwrap());
        let m_bm = self.mutator();
        let _ =
            self.builder
                .ins()
                .call_indirect(sig_ref, bm_fn, &[m_bm, buf_base, bm_argc, out_addr]);
        self.builder.ins().jump(done_bb, &[]);

        // RAW_FUNCTION / REALIZED_FUNCTION: `args = [eval_args...]`
        self.builder.switch_to_block(raw_bb);
        for (i, &av) in eval_args.iter().enumerate() {
            self.store_value_at(buf_base, i32::try_from(i * VALUE_SIZE).unwrap(), av);
        }
        let raw_fn = self.builder.ins().load(
            types::I64,
            mem,
            cp,
            i32::try_from(RAW_FUNCTION_FN_PTR_OFFSET).unwrap(),
        );
        let raw_argc = self
            .builder
            .ins()
            .iconst(types::I64, i64::try_from(eval_args.len()).unwrap());
        let m_raw = self.mutator();
        let _ = self.builder.ins().call_indirect(
            sig_ref,
            raw_fn,
            &[m_raw, buf_base, raw_argc, out_addr],
        );
        self.builder.ins().jump(done_bb, &[]);

        self.builder.switch_to_block(done_bb);
        let res = self.load_value_from_slot(out_slot);
        self.emit_exception_check(unwind);
        Ok(res)
    }

    fn lower_builtin_call(
        &mut self,
        native_key: &str,
        type_args: &[ir::Value],
        value_arg_ops: &[Operand],
        unwind: Option<BlockId>,
    ) -> Result<ir::Value, UnsupportedMir> {
        let mut args = Vec::with_capacity(value_arg_ops.len());
        for op in value_arg_ops {
            args.push(self.lower_operand(op, unwind)?);
        }

        let fn_name = &self.spec.display_name;
        let arg = |idx: usize| -> Result<ir::Value, UnsupportedMir> {
            args.get(idx).copied().ok_or_else(|| UnsupportedMir {
                function: fn_name.clone(),
                construct: format!("BuiltinCall({native_key})"),
                detail: format!(
                    "expected at least {} argument(s), got {}",
                    idx + 1,
                    args.len()
                ),
            })
        };

        let rt = &self.symbols.runtime;

        match native_key {
            // ── Array builtins ────────────────────────────────────────────
            "baml.Array.length" => {
                let (ah, ap) = self.unpack_val(arg(0)?);
                let fref = self.func_ref(rt.array_len.call_target());
                let call = self.builder.ins().call(fref, &[ah, ap]);
                let len = self.builder.inst_results(call)[0];
                Ok(self.int_val(len))
            }
            "baml.Array.push" => {
                let arr = arg(0)?;
                let (ah, ap) = self.unpack_val(arr);
                let (vh, vp) = self.unpack_val(arg(1)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.array_push.call_target());
                let _ = self.builder.ins().call(fref, &[m, ah, ap, vh, vp]);
                self.emit_exception_check(unwind);
                // `Array.push` returns the new array length.
                let (ah2, ap2) = self.unpack_val(arr);
                let lref = self.func_ref(rt.array_len.call_target());
                let lcall = self.builder.ins().call(lref, &[ah2, ap2]);
                let new_len = self.builder.inst_results(lcall)[0];
                Ok(self.int_val(new_len))
            }
            "baml.Array.pop" => {
                let (ah, ap) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                let res = self.call_rt_out(rt.array_pop.call_target(), &[m, ah, ap]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml.Array.at" => {
                let arr = arg(0)?;
                let (ah, ap) = self.unpack_val(arr);
                let (_, idx_i64) = self.unpack_val(arg(1)?);
                let lref = self.func_ref(rt.array_len.call_target());
                let lcall = self.builder.ins().call(lref, &[ah, ap]);
                let len = self.builder.inst_results(lcall)[0];
                let neg_len = self.builder.ins().ineg(len);
                let ge_min =
                    self.builder
                        .ins()
                        .icmp(IntCC::SignedGreaterThanOrEqual, idx_i64, neg_len);
                let lt_max = self.builder.ins().icmp(IntCC::SignedLessThan, idx_i64, len);
                let ok = self.builder.ins().band(ge_min, lt_max);

                let in_bb = self.builder.create_block();
                let oob_bb = self.builder.create_block();
                let merge_bb = self.builder.create_block();
                self.builder.append_block_param(merge_bb, types::I128);
                self.builder.ins().brif(ok, in_bb, &[], oob_bb, &[]);

                self.builder.switch_to_block(in_bb);
                let (ah2, ap2) = self.unpack_val(arr);
                let m = self.mutator();
                let got = self.call_rt_out(rt.array_get.call_target(), &[m, ah2, ap2, idx_i64]);
                self.builder.ins().jump(merge_bb, &[got.into()]);

                self.builder.switch_to_block(oob_bb);
                let null = self.null_val();
                self.builder.ins().jump(merge_bb, &[null.into()]);

                self.builder.switch_to_block(merge_bb);
                let v = self.builder.block_params(merge_bb)[0];
                self.builder.declare_value_needs_stack_map(v);
                Ok(v)
            }
            "baml.Array.slice" => {
                let (ah, ap) = self.unpack_val(arg(0)?);
                let (_, start) = self.unpack_val(arg(1)?);
                let (_, end) = self.unpack_val(arg(2)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.array_slice.call_target(), &[m, ah, ap, start, end]))
            }
            "baml.Array.join" => {
                let (ah, ap) = self.unpack_val(arg(0)?);
                let (sh, sp) = self.unpack_val(arg(1)?);
                let m = self.mutator();
                let res = self.call_rt_out(rt.array_join.call_target(), &[m, ah, ap, sh, sp]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml.Array.reverse" => {
                let (ah, ap) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.array_reverse.call_target(), &[m, ah, ap]))
            }
            "baml.Array.concat" => {
                let (ah, ap) = self.unpack_val(arg(0)?);
                let (bh, bp) = self.unpack_val(arg(1)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.array_concat.call_target(), &[m, ah, ap, bh, bp]))
            }
            "baml.Array._copy" => {
                let arr = arg(0)?;
                let (ah, ap) = self.unpack_val(arr);
                let lref = self.func_ref(rt.array_len.call_target());
                let lcall = self.builder.ins().call(lref, &[ah, ap]);
                let len = self.builder.inst_results(lcall)[0];
                let zero = self.builder.ins().iconst(types::I64, 0);
                let (ah2, ap2) = self.unpack_val(arr);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.array_slice.call_target(), &[m, ah2, ap2, zero, len]))
            }
            "baml.Array._results" => {
                let (ah, ap) = self.unpack_val(arg(0)?);
                let lref = self.func_ref(rt.array_len.call_target());
                let lcall = self.builder.ins().call(lref, &[ah, ap]);
                let len = self.builder.inst_results(lcall)[0];
                let elem_ty = if let Some(&ta) = type_args.first() {
                    self.unpack_val(ta).1
                } else {
                    self.builder.ins().iconst(types::I64, 0)
                };
                let m = self.mutator();
                let out = self.call_rt_out(rt.alloc_array.call_target(), &[m, len, elem_ty]);
                // Storage is already zeroed (`Value::NULL` per slot); set `out.len = len`.
                let (_, out_ptr) = self.unpack_val(out);
                self.builder.ins().store(
                    MemFlagsData::trusted(),
                    len,
                    out_ptr,
                    i32::try_from(ARRAY_LEN_OFFSET).unwrap(),
                );
                Ok(out)
            }

            // ── Map builtins ──────────────────────────────────────────────
            "baml.Map.length" => {
                let (mh, mp) = self.unpack_val(arg(0)?);
                let fref = self.func_ref(rt.map_len.call_target());
                let call = self.builder.ins().call(fref, &[mh, mp]);
                let len = self.builder.inst_results(call)[0];
                Ok(self.int_val(len))
            }
            "baml.Map.has" => {
                let (mh, mp) = self.unpack_val(arg(0)?);
                let (kh, kp) = self.unpack_val(arg(1)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.map_has.call_target());
                let call = self.builder.ins().call(fref, &[m, mh, mp, kh, kp]);
                let has = self.builder.inst_results(call)[0];
                Ok(self.bool_val(has))
            }
            "baml.Map.get" | "baml.json.field" => {
                let (mh, mp) = self.unpack_val(arg(0)?);
                let (kh, kp) = self.unpack_val(arg(1)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.map_get_or_null.call_target(), &[m, mh, mp, kh, kp]))
            }
            "baml.Map.index" => {
                let (mh, mp) = self.unpack_val(arg(0)?);
                let (kh, kp) = self.unpack_val(arg(1)?);
                let m = self.mutator();
                let res = self.call_rt_out(rt.map_get.call_target(), &[m, mh, mp, kh, kp]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml.Map.set" => {
                let map = arg(0)?;
                let key = arg(1)?;
                let val = arg(2)?;
                let (mh, mp) = self.unpack_val(map);
                let (kh, kp) = self.unpack_val(key);
                // `Map.set` returns the previous value (or `null` if absent).
                let m1 = self.mutator();
                let prev =
                    self.call_rt_out(rt.map_get_or_null.call_target(), &[m1, mh, mp, kh, kp]);
                let (mh2, mp2) = self.unpack_val(map);
                let (kh2, kp2) = self.unpack_val(key);
                let (vh, vp) = self.unpack_val(val);
                let m2 = self.mutator();
                let fref = self.func_ref(rt.map_set.call_target());
                let _ = self
                    .builder
                    .ins()
                    .call(fref, &[m2, mh2, mp2, kh2, kp2, vh, vp]);
                self.emit_exception_check(unwind);
                Ok(prev)
            }
            "baml.Map.delete" => {
                let (mh, mp) = self.unpack_val(arg(0)?);
                let (kh, kp) = self.unpack_val(arg(1)?);
                let m = self.mutator();
                let res = self.call_rt_out(rt.map_remove.call_target(), &[m, mh, mp, kh, kp]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml.Map.keys" => {
                let (mh, mp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.map_keys.call_target(), &[m, mh, mp]))
            }
            "baml.Map.values" => {
                let (mh, mp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.map_values.call_target(), &[m, mh, mp]))
            }

            // ── String builtins ───────────────────────────────────────────
            "baml.String.char_count" | "baml.String.length" => {
                let (sh, sp) = self.unpack_val(arg(0)?);
                let fref = self.func_ref(rt.string_len.call_target());
                let call = self.builder.ins().call(fref, &[sh, sp]);
                let len = self.builder.inst_results(call)[0];
                Ok(self.int_val(len))
            }
            "baml.String.byte_length" => {
                let (sh, sp) = self.unpack_val(arg(0)?);
                let fref = self.func_ref(rt.string_byte_len.call_target());
                let call = self.builder.ins().call(fref, &[sh, sp]);
                let len = self.builder.inst_results(call)[0];
                Ok(self.int_val(len))
            }
            "baml.String.slice" => {
                let (sh, sp) = self.unpack_val(arg(0)?);
                let (_, start) = self.unpack_val(arg(1)?);
                let (_, end) = self.unpack_val(arg(2)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.string_slice.call_target(), &[m, sh, sp, start, end]))
            }
            "baml.String.chars" => {
                let s_val = arg(0)?;
                let (sh, sp) = self.unpack_val(s_val);
                let lref = self.func_ref(rt.string_len.call_target());
                let lcall = self.builder.ins().call(lref, &[sh, sp]);
                let len = self.builder.inst_results(lcall)[0];
                let null_ty = self.builder.ins().iconst(types::I64, 0);
                let m_arr = self.mutator();
                let arr = self.call_rt_out(rt.alloc_array.call_target(), &[m_arr, len, null_ty]);

                let idx_var = self.builder.declare_var(types::I64);
                let zero = self.builder.ins().iconst(types::I64, 0);
                self.builder.def_var(idx_var, zero);

                let loop_hdr = self.builder.create_block();
                let loop_body = self.builder.create_block();
                let loop_exit = self.builder.create_block();
                self.builder.ins().jump(loop_hdr, &[]);

                self.builder.switch_to_block(loop_hdr);
                let cur_i = self.builder.use_var(idx_var);
                let cond = self.builder.ins().icmp(IntCC::SignedLessThan, cur_i, len);
                self.builder
                    .ins()
                    .brif(cond, loop_body, &[], loop_exit, &[]);

                self.builder.switch_to_block(loop_body);
                let next_i = self.builder.ins().iadd_imm_s(cur_i, 1);
                let (sh2, sp2) = self.unpack_val(s_val);
                let m_sl = self.mutator();
                let ch = self.call_rt_out(
                    rt.string_slice.call_target(),
                    &[m_sl, sh2, sp2, cur_i, next_i],
                );
                let (ah, ap) = self.unpack_val(arr);
                let (ch_h, ch_p) = self.unpack_val(ch);
                let m_push = self.mutator();
                let push_ref = self.func_ref(rt.array_push.call_target());
                let _ = self
                    .builder
                    .ins()
                    .call(push_ref, &[m_push, ah, ap, ch_h, ch_p]);
                self.builder.def_var(idx_var, next_i);
                self.builder.ins().jump(loop_hdr, &[]);

                self.builder.switch_to_block(loop_exit);
                Ok(arr)
            }

            // ── Structural formatting & equality ──────────────────────────
            "baml._to_string_primitive"
            | "baml._to_string_default"
            | "reflect.Type._to_string_impl"
            | "baml.Uint8Array._to_string_impl" => {
                let (vh, vp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                let res = self.call_rt_out(rt.value_to_string.call_target(), &[m, vh, vp]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml._equals_structural_default" => {
                let (lh, lp) = self.unpack_val(arg(0)?);
                let (rh, rp) = self.unpack_val(arg(1)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.value_eq.call_target());
                let call = self.builder.ins().call(fref, &[m, lh, lp, rh, rp]);
                let eq = self.builder.inst_results(call)[0];
                self.emit_exception_check(unwind);
                Ok(self.bool_val(eq))
            }
            "baml._cleanup_begin" => {
                let one = self.builder.ins().iconst(types::I64, 1);
                Ok(self.bool_val(one))
            }

            // ── JSON builtins ─────────────────────────────────────────────
            "baml.json.parse" => {
                let (sh, sp) = self.unpack_val(arg(0)?);
                let unknown_ty = self
                    .data_addr(self.symbols.type_data[self.reach.type_index(&TypeKey::Unknown)]);
                let m = self.mutator();
                let res = self.call_rt_out(rt.json_parse.call_target(), &[m, sh, sp, unknown_ty]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml.json._decode" => {
                let (sh, sp) = self.unpack_val(arg(0)?);
                let ty_ptr = if let Some(&ta) = type_args.first() {
                    self.unpack_val(ta).1
                } else {
                    self.data_addr(self.symbols.type_data[self.reach.type_index(&TypeKey::Unknown)])
                };
                let m = self.mutator();
                let res = self.call_rt_out(rt.json_parse.call_target(), &[m, sh, sp, ty_ptr]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml.json._stringify" => {
                let (vh, vp) = self.unpack_val(arg(0)?);
                let null_ty = self.builder.ins().iconst(types::I64, 0);
                let m = self.mutator();
                let res = self.call_rt_out(rt.json_stringify.call_target(), &[m, vh, vp, null_ty]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml.json._from" => {
                // Convert any BAML value (honoring custom `ToJson` hooks) to a dynamic `json` value.
                let (vh, vp) = self.unpack_val(arg(0)?);
                let null_ty = self.builder.ins().iconst(types::I64, 0);
                let m1 = self.mutator();
                let s = self.call_rt_out(rt.json_stringify.call_target(), &[m1, vh, vp, null_ty]);
                self.emit_exception_check(unwind);
                let (sh, sp) = self.unpack_val(s);
                let unknown_ty = self
                    .data_addr(self.symbols.type_data[self.reach.type_index(&TypeKey::Unknown)]);
                let m2 = self.mutator();
                let res = self.call_rt_out(rt.json_parse.call_target(), &[m2, sh, sp, unknown_ty]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml._to_json_default" => {
                // Structural-only top-level conversion (bypasses top-level `to_json_fn`
                // so custom `ToJson` hooks can delegate without infinite recursion).
                let (vh, vp) = self.unpack_val(arg(0)?);
                let null_ty = self.builder.ins().iconst(types::I64, 0);
                let m1 = self.mutator();
                let s = self.call_rt_out(
                    rt.json_stringify_structural.call_target(),
                    &[m1, vh, vp, null_ty],
                );
                self.emit_exception_check(unwind);
                let (sh, sp) = self.unpack_val(s);
                let unknown_ty = self
                    .data_addr(self.symbols.type_data[self.reach.type_index(&TypeKey::Unknown)]);
                let m2 = self.mutator();
                let res = self.call_rt_out(rt.json_parse.call_target(), &[m2, sh, sp, unknown_ty]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml.json._to" => {
                // Convert a dynamic `json` value into `T` (honoring custom `FromJson` hooks).
                let (jh, jp) = self.unpack_val(arg(0)?);
                let null_ty = self.builder.ins().iconst(types::I64, 0);
                let m1 = self.mutator();
                let s = self.call_rt_out(rt.json_stringify.call_target(), &[m1, jh, jp, null_ty]);
                self.emit_exception_check(unwind);
                let (sh, sp) = self.unpack_val(s);
                let ty_ptr = if let Some(&ta) = type_args.first() {
                    self.unpack_val(ta).1
                } else {
                    self.data_addr(self.symbols.type_data[self.reach.type_index(&TypeKey::Unknown)])
                };
                let m2 = self.mutator();
                let res = self.call_rt_out(rt.json_parse.call_target(), &[m2, sh, sp, ty_ptr]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml._from_json_structural_default" => {
                // Structural-only top-level parse (bypasses top-level `from_json_fn`
                // so custom `FromJson` hooks can delegate without infinite recursion).
                let (jh, jp) = self.unpack_val(arg(0)?);
                let null_ty = self.builder.ins().iconst(types::I64, 0);
                let m1 = self.mutator();
                let s = self.call_rt_out(rt.json_stringify.call_target(), &[m1, jh, jp, null_ty]);
                self.emit_exception_check(unwind);
                let (sh, sp) = self.unpack_val(s);
                let ty_ptr = if let Some(&ta) = type_args.first() {
                    self.unpack_val(ta).1
                } else {
                    self.data_addr(self.symbols.type_data[self.reach.type_index(&TypeKey::Unknown)])
                };
                let m2 = self.mutator();
                let res = self.call_rt_out(
                    rt.json_parse_structural.call_target(),
                    &[m2, sh, sp, ty_ptr],
                );
                self.emit_exception_check(unwind);
                Ok(res)
            }

            // ── Core I/O, Sys & Env builtins ──────────────────────────────
            "baml.io.println" => {
                let (vh, vp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.println.call_target());
                let _ = self.builder.ins().call(fref, &[m, vh, vp]);
                self.emit_exception_check(unwind);
                Ok(self.null_val())
            }
            "baml.io.eprintln" => {
                let (vh, vp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.eprintln.call_target());
                let _ = self.builder.ins().call(fref, &[m, vh, vp]);
                self.emit_exception_check(unwind);
                Ok(self.null_val())
            }
            "baml.sys.collect_garbage" => {
                let m = self.mutator();
                let fref = self.func_ref(rt.collect.call_target());
                let _ = self.builder.ins().call(fref, &[m]);
                Ok(self.null_val())
            }
            "baml.sys.argv" => {
                let m = self.mutator();
                Ok(self.call_rt_out(rt.argv.call_target(), &[m]))
            }
            "baml.env.get" => {
                let (kh, kp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.env_get.call_target(), &[m, kh, kp]))
            }

            other => Err(self.unsupported("BuiltinCall", format!("unsupported builtin `{other}`"))),
        }
    }
}
