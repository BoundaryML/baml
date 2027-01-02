use baml_bcu::{
    LocalTypeDecl,
    mir::{
        AggregateKind, CellId, Constant, IndexKind, Operand as MOp, Place, RuntimeTy, TyTemplate,
    },
};
use baml_native_plan::{
    patterns::is_prim_map_access,
    reach::dest_list_elem_template,
    runtime_imports::RtImport,
    static_meta::{instance_value_header, nominal_type_tag},
};
use bex2_abi::{
    ARRAY_LEN_OFFSET, ARRAY_PTR_OFFSET, ARRAY_STORAGE_CAPACITY_OFFSET, ARRAY_STORAGE_DATA_OFFSET,
    CELL_SIZE, CELL_VALUE_OFFSET, CLOSURE_CAPTURES_OFFSET, INSTANCE_CLASS_OFFSET,
    INSTANCE_SLOTS_OFFSET, INSTANCE_TYPE_ARGS_OFFSET, INSTANCE_TYPE_TAG_OFFSET,
    LARGE_OBJECT_THRESHOLD, OBJECT_HEADER_FLAGS_OFFSET, OBJECT_HEADER_LAYOUT_OFFSET,
    OS_WORKER_ALLOCATION_CURSOR_OFFSET, OS_WORKER_ALLOCATION_LIMIT_OFFSET, TAG_OBJ_CELL,
    TAG_OBJ_SLOT_REF, TUPLE_DATA_OFFSET, TUPLE_SLOT_SIZE, TUPLE_SLOT_VALUE_OFFSET, VALUE_SIZE,
    WORD_SIZE, instance_alloc_size,
};
use bex2_heap_types::{ObjectHeaderFlags, ObjectLayout, TAG_TRUNC_CLASS, TruncatedTypeTag};
use wasm_encoder::Instruction as I;

use super::{
    RuntimeProfile,
    func::{FnCx, R, Val, mem},
    rt::A,
    u32_of,
    values::len32,
};
use crate::ir::{LocalId, Operand, ValueLocal};

impl<'a> FnCx<'_, 'a> {
    pub(crate) fn static_place_ty(&self, place: &Place) -> Option<&'a RuntimeTy> {
        let body = self.body;
        match place {
            Place::Local(l) if !body.locals[l.0].is_captured => Some(&body.locals[l.0].ty),
            Place::Deref(CellId::Local(l)) => Some(&body.locals[l.0].ty),
            Place::Deref(CellId::Capture(idx)) => body.captures.get(*idx)?.as_ref(),
            Place::Field { base, field } => {
                if let Some(RuntimeTy::Class(cid, _)) = self.static_place_ty(base)
                    && let LocalTypeDecl::Class(cls) = &self.m.program.type_def(*cid).1.decl
                {
                    return cls.fields.get(*field).map(|f| &f.ty);
                }
                None
            }
            _ => None,
        }
    }

    pub(crate) fn static_operand_ty(&self, op: &MOp) -> Option<&'a RuntimeTy> {
        static STR_TY: RuntimeTy = RuntimeTy::String;
        static INT_TY: RuntimeTy = RuntimeTy::Int;
        static BOOL_TY: RuntimeTy = RuntimeTy::Bool;
        match op {
            MOp::Copy(p) | MOp::Move(p) => self.static_place_ty(p),
            MOp::Constant(Constant::String(_)) => Some(&STR_TY),
            MOp::Constant(Constant::Int(_)) => Some(&INT_TY),
            MOp::Constant(Constant::Bool(_)) => Some(&BOOL_TY),
            MOp::Constant(_) => None,
        }
    }

    pub(crate) fn push_is_layout(&mut self, v: ValueLocal, layout: ObjectLayout) -> LocalId {
        let res = self.new_i32();
        self.i32c(0);
        self.set(res);
        let obj = self.block();
        let done = self.block();
        self.get(v.header);
        self.i(I::I32WrapI64);
        self.i32c(TruncatedTypeTag::OMITTED.raw().cast_signed());
        self.i(I::I32GtU);
        self.br_stack(obj, done);
        self.switch_to(obj);
        self.push_ptr(v);
        self.i(I::I32Load8U(mem(u32_of(OBJECT_HEADER_LAYOUT_OFFSET), 0)));
        self.i32c(i32::from(layout as u8));
        self.i(I::I32Eq);
        self.set(res);
        self.goto(done);
        self.switch_to(done);
        res
    }

    fn field_offset(&mut self, base_val: ValueLocal, base: &Place, field: usize) -> FieldOff {
        match self.static_place_ty(base) {
            Some(RuntimeTy::Class(cid, _)) => {
                if let LocalTypeDecl::Class(cls) = &self.m.program.type_def(*cid).1.decl {
                    let slot = cls.generic_param_count as usize + field;
                    return FieldOff::Const(u32_of(INSTANCE_SLOTS_OFFSET + slot * VALUE_SIZE));
                }
            }
            Some(RuntimeTy::Tuple(_)) => {
                return FieldOff::Const(u32_of(
                    TUPLE_DATA_OFFSET + field * TUPLE_SLOT_SIZE + TUPLE_SLOT_VALUE_OFFSET,
                ));
            }
            _ => {}
        }
        let is_inst = self.push_is_layout(base_val, ObjectLayout::Instance);
        let off = self.new_i32();
        let inst = self.block();
        let other = self.block();
        let merge = self.block();
        self.br(is_inst, inst, other);
        self.switch_to(inst);
        self.push_ptr(base_val);
        self.i(I::I32Load16U(mem(u32_of(INSTANCE_TYPE_ARGS_OFFSET), 1)));
        self.i32c(len32(field));
        self.i(I::I32Add);
        self.i32c(len32(VALUE_SIZE));
        self.i(I::I32Mul);
        self.i32c(len32(INSTANCE_SLOTS_OFFSET));
        self.i(I::I32Add);
        self.set(off);
        self.goto(merge);
        self.switch_to(other);
        self.i32c(len32(
            TUPLE_DATA_OFFSET + field * TUPLE_SLOT_SIZE + TUPLE_SLOT_VALUE_OFFSET,
        ));
        self.set(off);
        self.goto(merge);
        self.switch_to(merge);
        FieldOff::Dyn(off)
    }

    fn field_addr(&mut self, base_val: ValueLocal, base: &Place, field: usize) -> (LocalId, u32) {
        match self.field_offset(base_val, base, field) {
            FieldOff::Const(c) => (self.derived_ptr(base_val), c),
            FieldOff::Dyn(off) => {
                self.push_ptr(base_val);
                self.get(off);
                self.i(I::I32Add);
                (self.pop_derived(), 0)
            }
        }
    }

    fn cell_ptr(&mut self, cell: CellId) -> R<LocalId> {
        match cell {
            CellId::Local(l) => {
                let c = self.read_local_boxed(l);
                Ok(self.derived_ptr(c))
            }
            CellId::Capture(idx) => self.capture_cell_ptr(idx),
        }
    }

    fn capture_cell_ptr(&mut self, idx: usize) -> R<LocalId> {
        let Some(clo) = self.closure else {
            return Err(self.unsupported(
                "CellId::Capture",
                "capture cell access in non-closure function",
            ));
        };
        let off = CLOSURE_CAPTURES_OFFSET + (self.spec.type_arity + idx) * WORD_SIZE;
        self.get(clo);
        self.i(I::I32Load(mem(u32_of(off), 2)));
        Ok(self.pop_derived())
    }

    fn emit_use_after_drop_check(&mut self, base_val: ValueLocal) {
        self.push_ptr(base_val);
        self.i(I::I32Load8U(mem(u32_of(OBJECT_HEADER_FLAGS_OFFSET), 0)));
        self.i32c(i32::from(ObjectHeaderFlags::DROPPED.bits()));
        self.i(I::I32And);
        let abort_bb = self.block();
        let cont_bb = self.block();
        self.br_stack(abort_bb, cont_bb);
        self.switch_to(abort_bb);
        let _ = self.rt_nocheck(RtImport::AssertNotDropped, &[A::V(base_val)]);
        self.goto(cont_bb);
        self.switch_to(cont_bb);
    }

    fn emit_slot_ref_deref_if_needed(&mut self, val: ValueLocal) -> R<ValueLocal> {
        let res = self.new_val();
        self.assign_val(res, val);
        self.get(val.header);
        self.i(I::I32WrapI64);
        self.i32c(TAG_OBJ_SLOT_REF.raw().cast_signed());
        self.i(I::I32Eq);
        let sr_bb = self.block();
        let merge_bb = self.block();
        self.br_stack(sr_bb, merge_bb);
        self.switch_to(sr_bb);
        let loaded = self.rt_out_check(RtImport::SlotRefLoad, &[A::W, A::V(val)])?;
        self.assign_val(res, loaded);
        self.goto(merge_bb);
        self.switch_to(merge_bb);
        Ok(res)
    }

    pub(crate) fn read_place(&mut self, place: &Place) -> R<ValueLocal> {
        match place {
            Place::Local(l) => Ok(self.read_local_boxed(*l)),
            Place::Capture(idx) => {
                let p = self.capture_cell_ptr(*idx)?;
                self.get(p);
                Ok(self.ptr_val(TAG_OBJ_CELL.raw()))
            }
            Place::Deref(cell) => {
                let p = self.cell_ptr(*cell)?;
                Ok(self.load_val(p, u32_of(CELL_VALUE_OFFSET)))
            }
            Place::Field { base, field } => {
                let bv = self.read_place(base)?;
                let is_class = matches!(self.static_place_ty(base), Some(RuntimeTy::Class(..)));
                if self.m.options.profile == RuntimeProfile::Checked && is_class {
                    self.emit_use_after_drop_check(bv);
                }
                let (p, off) = self.field_addr(bv, base, *field);
                let val = self.load_val(p, off);
                if self.m.has_slot_refs && is_class {
                    self.emit_slot_ref_deref_if_needed(val)
                } else {
                    Ok(val)
                }
            }
            Place::Index { base, index, kind } => {
                let bv = self.read_place(base)?;
                match kind {
                    IndexKind::Array => {
                        let iv = self.read_local(*index);
                        self.push_i64(iv);
                        let idx = self.pop_i64();
                        self.array_get_fast(base, bv, idx)
                    }
                    IndexKind::Map => {
                        let k = self.read_local_boxed(*index);
                        if is_prim_map_access(
                            self.static_place_ty(base),
                            self.static_place_ty(&Place::Local(*index)),
                        ) {
                            self.rt_out_check(RtImport::MapGetPrim, &[A::W, A::V(bv), A::V(k)])
                        } else {
                            self.resumable_op(RtImport::MapGet, &[A::W, A::V(bv), A::V(k)])
                        }
                    }
                }
            }
        }
    }

    fn array_get_fast(&mut self, base: &Place, arr: ValueLocal, idx: LocalId) -> R<ValueLocal> {
        let res = self.new_val();
        let known_list = matches!(self.static_place_ty(base), Some(RuntimeTy::List(_)));
        let load = self.block();
        let slow = self.block();
        let merge = self.block();
        if !known_list {
            let is_arr = self.push_is_layout(arr, ObjectLayout::Array);
            let bounds = self.block();
            self.br(is_arr, bounds, slow);
            self.switch_to(bounds);
        }
        self.get(idx);
        self.push_ptr(arr);
        self.i(I::I64Load(mem(u32_of(ARRAY_LEN_OFFSET), 3)));
        self.i(I::I64LtU);
        self.br_stack(load, slow);
        self.switch_to(load);
        self.push_ptr(arr);
        self.i(I::I32Load(mem(u32_of(ARRAY_PTR_OFFSET), 2)));
        self.get(idx);
        self.i(I::I32WrapI64);
        self.i32c(4);
        self.i(I::I32Shl);
        self.i(I::I32Add);
        let ep = self.pop_derived();
        let v = self.load_val(ep, u32_of(ARRAY_STORAGE_DATA_OFFSET));
        self.assign_val(res, v);
        self.goto(merge);
        self.switch_to(slow);
        let v = self.rt_out_check(
            RtImport::ArrayGet,
            &[A::W, A::V(arr), A::I64(Operand::Local(idx))],
        )?;
        self.assign_val(res, v);
        self.goto(merge);
        self.switch_to(merge);
        Ok(res)
    }

    pub(crate) fn array_push_fast(
        &mut self,
        arr: ValueLocal,
        val: ValueLocal,
        check_exc: bool,
        known_list: bool,
        needs_barrier: bool,
    ) -> R<ValueLocal> {
        let res = self.new_val();
        let fast = self.block();
        let slow = self.block();
        let merge = self.block();
        if !known_list {
            let is_arr = self.push_is_layout(arr, ObjectLayout::Array);
            let check_cap = self.block();
            self.br(is_arr, check_cap, slow);
            self.switch_to(check_cap);
        }

        let len = self.new_i64();
        self.push_ptr(arr);
        self.i(I::I64Load(mem(u32_of(ARRAY_LEN_OFFSET), 3)));
        self.set(len);
        let storage = self.new_derived();
        self.push_ptr(arr);
        self.i(I::I32Load(mem(u32_of(ARRAY_PTR_OFFSET), 2)));
        self.set(storage);
        self.get(len);
        self.get(storage);
        self.i(I::I64Load(mem(u32_of(ARRAY_STORAGE_CAPACITY_OFFSET), 3)));
        self.i(I::I64LtU);
        self.br_stack(fast, slow);

        self.switch_to(fast);
        self.get(storage);
        self.get(len);
        self.i(I::I32WrapI64);
        self.i32c(4);
        self.i(I::I32Shl);
        self.i(I::I32Add);
        let ep = self.pop_derived();
        self.store_val_maybe_barrier(ep, u32_of(ARRAY_STORAGE_DATA_OFFSET), val, needs_barrier);
        let new_len = self.new_i64();
        self.get(len);
        self.i64c(1);
        self.i(I::I64Add);
        self.set(new_len);
        self.push_ptr(arr);
        self.get(new_len);
        self.i(I::I64Store(mem(u32_of(ARRAY_LEN_OFFSET), 3)));
        self.get(new_len);
        let fast_res = self.val_with_header(i64::from(TruncatedTypeTag::INT.raw()));
        self.assign_val(res, fast_res);
        self.goto(merge);

        self.switch_to(slow);
        let r = self.rt_call(
            RtImport::ArrayPush,
            &[A::W, A::V(arr), A::V(val)],
            check_exc,
        )?[0];
        let slow_res = self.boxed(Val::Int(r));
        self.assign_val(res, slow_res);
        self.goto(merge);

        self.switch_to(merge);
        Ok(res)
    }

    pub(crate) fn alloc_cell_fast(&mut self, init: ValueLocal) -> R<ValueLocal> {
        if self.m.options.profile == RuntimeProfile::Checked {
            return self.rt_out(RtImport::AllocCell, &[A::W, A::V(init)]);
        }
        let res = self.new_val();
        let cur = self.new_i32();
        self.worker();
        self.i(I::I32Load(mem(
            u32_of(OS_WORKER_ALLOCATION_CURSOR_OFFSET),
            2,
        )));
        self.set(cur);
        self.worker();
        self.i(I::I32Load(mem(
            u32_of(OS_WORKER_ALLOCATION_LIMIT_OFFSET),
            2,
        )));
        self.get(cur);
        self.i(I::I32Sub);
        self.i32c(len32(CELL_SIZE));
        self.i(I::I32GeU);
        let fast = self.block();
        let slow = self.block();
        let merge = self.block();
        self.br_stack(fast, slow);

        self.switch_to(fast);
        self.worker();
        self.get(cur);
        self.i32c(len32(CELL_SIZE));
        self.i(I::I32Add);
        self.i(I::I32Store(mem(
            u32_of(OS_WORKER_ALLOCATION_CURSOR_OFFSET),
            2,
        )));
        let raw = self.new_derived();
        self.get(cur);
        self.set(raw);
        self.get(raw);
        self.i64c(i64::from(ObjectLayout::Cell as u8));
        self.i(I::I64Store(mem(0, 3)));
        self.get(raw);
        self.i64c(0);
        self.i(I::I64Store(mem(8, 3)));
        self.store_val_plain(raw, u32_of(CELL_VALUE_OFFSET), init);
        self.get(raw);
        let fast_val = self.ptr_val(TAG_OBJ_CELL.raw());
        self.assign_val(res, fast_val);
        self.goto(merge);

        self.switch_to(slow);
        let slow_val = self.rt_out(RtImport::AllocCell, &[A::W, A::V(init)])?;
        self.assign_val(res, slow_val);
        self.goto(merge);

        self.switch_to(merge);
        Ok(res)
    }

    pub(crate) fn array_at_fast(&mut self, arr: ValueLocal, idx: LocalId) -> ValueLocal {
        let res = self.null_val();
        let is_arr = self.push_is_layout(arr, ObjectLayout::Array);
        let bounds = self.block();
        let load = self.block();
        let merge = self.block();
        self.br(is_arr, bounds, merge);
        self.switch_to(bounds);
        let len = self.new_i64();
        self.push_ptr(arr);
        self.i(I::I64Load(mem(u32_of(ARRAY_LEN_OFFSET), 3)));
        self.set(len);
        let resolved = self.new_i64();
        self.get(idx);
        self.get(len);
        self.i(I::I64Add);
        self.get(idx);
        self.get(idx);
        self.i64c(0);
        self.i(I::I64LtS);
        self.i(I::Select);
        self.set(resolved);
        self.get(resolved);
        self.get(len);
        self.i(I::I64LtU);
        self.br_stack(load, merge);
        self.switch_to(load);
        self.push_ptr(arr);
        self.i(I::I32Load(mem(u32_of(ARRAY_PTR_OFFSET), 2)));
        self.get(resolved);
        self.i(I::I32WrapI64);
        self.i32c(4);
        self.i(I::I32Shl);
        self.i(I::I32Add);
        let ep = self.pop_derived();
        let v = self.load_val(ep, u32_of(ARRAY_STORAGE_DATA_OFFSET));
        self.assign_val(res, v);
        self.goto(merge);
        self.switch_to(merge);
        res
    }

    pub(crate) fn write_place_val(&mut self, place: &Place, v: Val) -> R<()> {
        if let Place::Local(l) = place {
            self.write_local(*l, v);
            return Ok(());
        }
        // Known unboxed immediate scalars (Int, Float, Bool) can never point into
        // the GC heap, so skip the card-marking write barrier!
        let needs_barrier = matches!(v, Val::Boxed(_));
        let b = self.boxed(v);
        self.write_place_inner(place, b, needs_barrier)
    }

    pub(crate) fn write_place(&mut self, place: &Place, v: ValueLocal) -> R<()> {
        self.write_place_inner(place, v, true)
    }

    fn store_val_maybe_barrier(
        &mut self,
        base: LocalId,
        off: u32,
        v: ValueLocal,
        needs_barrier: bool,
    ) {
        if needs_barrier {
            self.store_val_barrier(base, off, v);
        } else {
            self.store_val_plain(base, off, v);
        }
    }

    fn write_place_inner(&mut self, place: &Place, v: ValueLocal, needs_barrier: bool) -> R<()> {
        match place {
            Place::Local(l) => {
                self.write_local(*l, Val::Boxed(v));
            }
            Place::Capture(idx) => {
                let p = self.capture_cell_ptr(*idx)?;
                self.store_val_maybe_barrier(p, u32_of(CELL_VALUE_OFFSET), v, needs_barrier);
            }
            Place::Deref(cell) => {
                let p = self.cell_ptr(*cell)?;
                self.store_val_maybe_barrier(p, u32_of(CELL_VALUE_OFFSET), v, needs_barrier);
            }
            Place::Field { base, field } => {
                let bv = self.read_place(base)?;
                let is_class = matches!(self.static_place_ty(base), Some(RuntimeTy::Class(..)));
                if self.m.options.profile == RuntimeProfile::Checked && is_class {
                    self.emit_use_after_drop_check(bv);
                }
                if self.m.has_slot_refs && is_class {
                    let foff = self.field_offset(bv, base, *field);
                    let cur = match foff {
                        FieldOff::Const(c) => {
                            let p = self.derived_ptr(bv);
                            self.load_val(p, c)
                        }
                        FieldOff::Dyn(off) => {
                            self.push_ptr(bv);
                            self.get(off);
                            self.i(I::I32Add);
                            let p = self.pop_derived();
                            self.load_val(p, 0)
                        }
                    };
                    self.get(cur.header);
                    self.i(I::I32WrapI64);
                    self.i32c(TAG_OBJ_SLOT_REF.raw().cast_signed());
                    self.i(I::I32Eq);
                    let sr_bb = self.block();
                    let direct_bb = self.block();
                    let merge_bb = self.block();
                    self.br_stack(sr_bb, direct_bb);

                    self.switch_to(sr_bb);
                    let _ =
                        self.rt_out_check(RtImport::SlotRefStore, &[A::W, A::V(cur), A::V(v)])?;
                    self.goto(merge_bb);

                    self.switch_to(direct_bb);
                    match foff {
                        FieldOff::Const(c) => {
                            let p = self.derived_ptr(bv);
                            self.store_val_maybe_barrier(p, c, v, needs_barrier);
                        }
                        FieldOff::Dyn(off) => {
                            self.push_ptr(bv);
                            self.get(off);
                            self.i(I::I32Add);
                            let p = self.pop_derived();
                            self.store_val_maybe_barrier(p, 0, v, needs_barrier);
                        }
                    }
                    self.goto(merge_bb);

                    self.switch_to(merge_bb);
                } else {
                    let (p, off) = self.field_addr(bv, base, *field);
                    self.store_val_maybe_barrier(p, off, v, needs_barrier);
                }
            }
            Place::Index { base, index, kind } => {
                let bv = self.read_place(base)?;
                match kind {
                    IndexKind::Array => {
                        let iv = self.read_local(*index);
                        self.push_i64(iv);
                        let idx = self.pop_i64();
                        self.array_set_fast(base, bv, idx, v, needs_barrier)?;
                    }
                    IndexKind::Map => {
                        let k = self.read_local_boxed(*index);
                        if is_prim_map_access(
                            self.static_place_ty(base),
                            self.static_place_ty(&Place::Local(*index)),
                        ) {
                            let _ = self.rt_out_check(
                                RtImport::MapSetPrim,
                                &[A::W, A::V(bv), A::V(k), A::V(v)],
                            )?;
                        } else {
                            let _ = self.resumable_op(
                                RtImport::MapSet,
                                &[A::W, A::V(bv), A::V(k), A::V(v)],
                            )?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn array_set_fast(
        &mut self,
        base: &Place,
        arr: ValueLocal,
        idx: LocalId,
        v: ValueLocal,
        needs_barrier: bool,
    ) -> R<()> {
        let known_list = matches!(self.static_place_ty(base), Some(RuntimeTy::List(_)));
        let store = self.block();
        let slow = self.block();
        let merge = self.block();
        if !known_list {
            let is_arr = self.push_is_layout(arr, ObjectLayout::Array);
            let bounds = self.block();
            self.br(is_arr, bounds, slow);
            self.switch_to(bounds);
        }
        self.get(idx);
        self.push_ptr(arr);
        self.i(I::I64Load(mem(u32_of(ARRAY_LEN_OFFSET), 3)));
        self.i(I::I64LtU);
        self.br_stack(store, slow);
        self.switch_to(store);
        self.push_ptr(arr);
        self.i(I::I32Load(mem(u32_of(ARRAY_PTR_OFFSET), 2)));
        self.get(idx);
        self.i(I::I32WrapI64);
        self.i32c(4);
        self.i(I::I32Shl);
        self.i(I::I32Add);
        let ep = self.pop_derived();
        self.store_val_maybe_barrier(ep, u32_of(ARRAY_STORAGE_DATA_OFFSET), v, needs_barrier);
        self.goto(merge);
        self.switch_to(slow);
        self.rt_check(
            RtImport::ArraySet,
            &[A::W, A::V(arr), A::I64(Operand::Local(idx)), A::V(v)],
        )?;
        self.goto(merge);
        self.switch_to(merge);
        Ok(())
    }

    fn dest_list_elem_type_val(&mut self, dest: Option<&Place>, construct: &str) -> R<ValueLocal> {
        let names =
            baml_native_plan::reach::type_param_names(self.spec.key.resolve(self.m.program));
        let tmpl = dest
            .and_then(|p| dest_list_elem_template(self.body, p, names))
            .unwrap_or(TyTemplate::Unknown);
        self.eval_ty_template_val(&tmpl, construct)
    }

    pub(crate) fn lower_aggregate(
        &mut self,
        kind: &AggregateKind,
        fields: &[MOp],
        dest: Option<&Place>,
    ) -> R<ValueLocal> {
        match kind {
            AggregateKind::Class {
                class,
                type_arg_templates,
                finalizable,
            } => {
                let mut tas = Vec::new();
                for t in type_arg_templates {
                    tas.push(self.eval_ty_template_val(t, "AggregateKind::Class")?);
                }
                let mut vals = Vec::new();
                for f in fields {
                    vals.push(self.lower_operand(f)?);
                }
                let (generic_count, field_count, has_drop_hook, is_panic) =
                    match &self.m.program.type_def(*class).1.decl {
                        LocalTypeDecl::Class(cls) => (
                            cls.generic_param_count as usize,
                            cls.fields.len(),
                            cls.drop_hook.is_some(),
                            cls.is_panic,
                        ),
                        _ => (0, vals.len(), false, false),
                    };
                if vals.len() > field_count {
                    return Err(self.unsupported(
                        "AggregateKind::Class",
                        format!(
                            "field count mismatch: got {} field values for class with {field_count} declared fields",
                            vals.len()
                        ),
                    ));
                }
                let slot_count = generic_count + field_count;
                let size = instance_alloc_size(slot_count);
                let runtime_alloc = *finalizable
                    || has_drop_hook
                    || size > LARGE_OBJECT_THRESHOLD
                    || self.m.options.profile == RuntimeProfile::Checked;
                let null = self.null_val();
                let slots: Vec<ValueLocal> = (0..generic_count)
                    .map(|g| tas.get(g).copied().unwrap_or(null))
                    .chain((0..field_count).map(|f| vals.get(f).copied().unwrap_or(null)))
                    .collect();
                if runtime_alloc {
                    let cp = self.class_ptr(*class)?;
                    let inst =
                        self.rt_out(RtImport::AllocInstance, &[A::W, A::P(Operand::Local(cp))])?;
                    let p = self.derived_ptr(inst);
                    for (i, s) in slots.iter().enumerate() {
                        self.store_val_barrier(
                            p,
                            u32_of(INSTANCE_SLOTS_OFFSET + i * VALUE_SIZE),
                            *s,
                        );
                    }
                    return Ok(inst);
                }
                let raw = self.new_derived();
                let cur = self.new_i32();
                self.worker();
                self.i(I::I32Load(mem(
                    u32_of(OS_WORKER_ALLOCATION_CURSOR_OFFSET),
                    2,
                )));
                self.set(cur);
                self.worker();
                self.i(I::I32Load(mem(
                    u32_of(OS_WORKER_ALLOCATION_LIMIT_OFFSET),
                    2,
                )));
                self.get(cur);
                self.i(I::I32Sub);
                self.i32c(len32(size));
                self.i(I::I32GeU);
                let fast = self.block();
                let slow = self.block();
                let done = self.block();
                self.br_stack(fast, slow);
                self.switch_to(fast);
                self.worker();
                self.get(cur);
                self.i32c(len32(size));
                self.i(I::I32Add);
                self.i(I::I32Store(mem(
                    u32_of(OS_WORKER_ALLOCATION_CURSOR_OFFSET),
                    2,
                )));
                self.get(cur);
                self.set(raw);
                self.goto(done);
                self.switch_to(slow);
                let r = self.rt_nocheck(RtImport::Alloc, &[A::W, A::P(Operand::I32(len32(size)))]);
                self.get(r[0]);
                self.set(raw);
                self.goto(done);
                self.switch_to(done);
                let word0 = u64::from(ObjectLayout::Instance as u8)
                    | ((generic_count as u64) << 16)
                    | ((field_count as u64) << 32);
                self.get(raw);
                self.i64c(word0.cast_signed());
                self.i(I::I64Store(mem(0, 3)));
                if self.m.is_scion() {
                    let full_tag = self.scion_type_tag_i64(*class);
                    self.get(raw);
                    self.get(full_tag);
                    self.i(I::I64Store(mem(u32_of(INSTANCE_TYPE_TAG_OFFSET), 3)));
                    let cp = self.class_ptr(*class)?;
                    self.get(raw);
                    self.get(cp);
                    self.i(I::I64ExtendI32U);
                    self.i(I::I64Store(mem(u32_of(INSTANCE_CLASS_OFFSET), 3)));
                    for (i, s) in slots.iter().enumerate() {
                        self.store_val_plain(
                            raw,
                            u32_of(INSTANCE_SLOTS_OFFSET + i * VALUE_SIZE),
                            *s,
                        );
                    }
                    let hdr =
                        self.scion_truncated_tag_hdr(full_tag, TAG_TRUNC_CLASS.raw(), is_panic);
                    let v = self.new_val();
                    self.get(hdr);
                    self.set(v.header);
                    self.get(raw);
                    self.i(I::I64ExtendI32U);
                    self.set(v.payload);
                    Ok(v)
                } else {
                    self.get(raw);
                    self.i64c(nominal_type_tag(*class).cast_signed());
                    self.i(I::I64Store(mem(u32_of(INSTANCE_TYPE_TAG_OFFSET), 3)));
                    let cp = self.class_ptr(*class)?;
                    self.get(raw);
                    self.get(cp);
                    self.i(I::I64ExtendI32U);
                    self.i(I::I64Store(mem(u32_of(INSTANCE_CLASS_OFFSET), 3)));
                    for (i, s) in slots.iter().enumerate() {
                        self.store_val_plain(
                            raw,
                            u32_of(INSTANCE_SLOTS_OFFSET + i * VALUE_SIZE),
                            *s,
                        );
                    }
                    self.get(raw);
                    self.i(I::I64ExtendI32U);
                    let hdr = instance_value_header(*class, is_panic);
                    Ok(self.val_with_header(hdr.cast_signed()))
                }
            }
            AggregateKind::Tuple { element_templates } => {
                let mut elems = Vec::new();
                for f in fields {
                    elems.push(self.lower_operand(f)?);
                }
                let mut tys = Vec::new();
                for i in 0..fields.len() {
                    let t = element_templates.get(i).unwrap_or(&TyTemplate::Unknown);
                    tys.push(self.eval_ty_template_val(t, "AggregateKind::Tuple")?);
                }
                let es = self.val_slice(&elems);
                let ts = self.val_slice(&tys);
                self.rt_out(
                    RtImport::AllocTuple,
                    &[
                        A::W,
                        A::P(es),
                        A::P(ts),
                        A::P(Operand::I32(len32(elems.len()))),
                    ],
                )
            }
            AggregateKind::Array => {
                let et = self.dest_list_elem_type_val(dest, "AggregateKind::Array")?;
                let mut vals = Vec::new();
                for f in fields {
                    vals.push(self.lower_operand(f)?);
                }
                self.alloc_array_with(et, &vals)
            }
        }
    }
}

enum FieldOff {
    Const(u32),
    Dyn(LocalId),
}
