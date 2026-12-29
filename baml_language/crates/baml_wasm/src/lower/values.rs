//! Operands, constants, rvalues, operators, and type tests.

use baml_bcu::{
    FuncId as MirFuncId, LocalTypeDecl, TypeDefId,
    mir::{
        BinOp, BoundFrame, Constant, Operand as MOp, OperandKind, Place, RuntimeTy, Rvalue,
        TyTemplate, TypeTest, UnaryOp,
    },
};
use baml_native_plan::{
    reach::{CompiledFuncKey, TypeKey, template_to_type_key},
    runtime_imports::RtImport,
    static_meta::nominal_type_tag,
};
use baml_type::typetag;
use bex2_abi::{
    ARRAY_LEN_OFFSET, ARRAY_PTR_OFFSET, ARRAY_SIZE, ARRAY_STORAGE_CAPACITY_OFFSET,
    ARRAY_STORAGE_DATA_OFFSET, ARRAY_TY_OFFSET, BigintOp, ENUM_VARIANT_INDEX_OFFSET,
    INSTANCE_TYPE_TAG_OFFSET, LARGE_OBJECT_THRESHOLD, OBJECT_HEADER_LAYOUT_OFFSET,
    OS_WORKER_ALLOCATION_CURSOR_OFFSET, OS_WORKER_ALLOCATION_LIMIT_OFFSET, PANIC_BIT, RtTrap,
    TAG_OBJ_ARRAY, TAG_OBJ_FUNCTION, TAG_OBJ_STRING, TAG_OBJ_TYPE, VALUE_SIZE, WORD_SIZE,
    truncate_enum_tag,
};
use bex2_heap_types::{ObjectLayout, TAG_TRUNC_ENUM, TruncatedTypeTag, TypeTag};
use wasm_encoder::Instruction as I;

use super::{
    RuntimeProfile,
    func::{FnCx, R, Val, mem},
    rt::A,
    u32_of,
};
use crate::ir::{DataSegId, Inst, LocalId, Operand, ValueLocal};

fn tt(t: TruncatedTypeTag) -> i32 {
    t.raw().cast_signed()
}

impl FnCx<'_, '_> {
    // ---- static tables ----

    /// Pushes the `i32` pointer in slot `idx` of static table segment `table`.
    pub(crate) fn push_table_ptr(&mut self, table: DataSegId, idx: usize) {
        self.inst(Inst::DataAddr {
            segment: table,
            offset: u32_of(idx * WORD_SIZE),
        });
        self.i(I::I32Load(mem(0, 2)));
    }

    pub(crate) fn scion_global_addr(
        &mut self,
        globals_ptr: LocalId,
        gid: baml_bcu::GlobalId,
    ) -> LocalId {
        let slot_data = {
            let mut sc = self.m.scion.as_ref().expect("scion mode").borrow_mut();
            let sc = &mut *sc;
            if sc.plan.is_local_global(gid) {
                let off = sc.baked.local_global_slots[&gid];
                sc.baked.intern_own_global(&mut sc.arena, off)
            } else {
                let sym = sc.plan.foreign_global_symbol(&mut sc.arena, gid);
                sc.baked.intern_foreign_global(&mut sc.arena, sym)
            }
        };
        self.get(globals_ptr);
        self.inst(Inst::ArenaDataAddr {
            id: slot_data,
            addend: 0,
        });
        self.i(I::I32Load(mem(0, 2)));
        self.i32c(len32(VALUE_SIZE));
        self.i(I::I32Mul);
        self.i(I::I32Add);
        self.pop_derived()
    }

    pub(crate) fn scion_type_tag_i64(&mut self, tid: TypeDefId) -> LocalId {
        let slot = {
            let mut sc = self.m.scion.as_ref().expect("scion mode").borrow_mut();
            let sc = &mut *sc;
            if let Some(&off) = sc.baked.local_type_tags.get(&tid) {
                sc.baked.intern_own_tag(&mut sc.arena, off)
            } else {
                let sym = sc.plan.foreign_type_tag_symbol(&mut sc.arena, tid);
                sc.baked.intern_foreign_tag(&mut sc.arena, sym)
            }
        };
        self.inst(Inst::ArenaDataAddr {
            id: slot,
            addend: 0,
        });
        self.i(I::I64Load(mem(0, 3)));
        self.pop_i64()
    }

    pub(crate) fn scion_truncated_tag_hdr(
        &mut self,
        tag: LocalId,
        fallback: u64,
        is_panic: bool,
    ) -> LocalId {
        self.get(tag);
        self.i64c(fallback.cast_signed());
        self.get(tag);
        self.i64c(i64::from(u32::MAX));
        self.i(I::I64LeU);
        self.i(I::Select);
        if is_panic {
            self.i64c(PANIC_BIT.cast_signed());
            self.i(I::I64Or);
        }
        self.pop_i64()
    }

    pub(crate) fn foreign_func_entry_idx(&mut self, fid: MirFuncId) -> LocalId {
        let slot = {
            let mut sc = self.m.scion.as_ref().expect("scion mode").borrow_mut();
            let sc = &mut *sc;
            let sym = sc.plan.foreign_func_symbol(&mut sc.arena, fid, true);
            sc.baked.intern_foreign_ptr(&mut sc.arena, sym)
        };
        self.inst(Inst::ArenaDataAddr {
            id: slot,
            addend: 0,
        });
        self.i(I::I32Load(mem(0, 2)));
        self.pop_i32()
    }

    pub(crate) fn class_ptr(&mut self, tid: TypeDefId) -> R<LocalId> {
        if let Some(sc_cell) = &self.m.scion {
            let (local_alloc, foreign_slot) = {
                let mut sc = sc_cell.borrow_mut();
                let sc = &mut *sc;
                if let Some(&ptr) = sc.baked.local_classes.get(&tid) {
                    (Some(ptr.allocation()), None)
                } else {
                    let sym = sc.plan.foreign_type_symbol(&mut sc.arena, tid);
                    (None, Some(sc.baked.intern_foreign_ptr(&mut sc.arena, sym)))
                }
            };
            if let Some(id) = local_alloc {
                self.inst(Inst::ArenaDataAddr { id, addend: 0 });
            } else {
                let id = foreign_slot.expect("checked");
                self.inst(Inst::ArenaDataAddr { id, addend: 0 });
                self.i(I::I32Load(mem(0, 2)));
            }
            return Ok(self.pop_i32());
        }
        let Some(&idx) = self.m.statics.class_idx.get(&tid) else {
            return Err(self.unsupported(
                "ClassPtr",
                format!("class {} not in static tables", tid.raw()),
            ));
        };
        let Some(t) = self.m.statics.classes else {
            return Err(self.unsupported(
                "ClassPtr",
                format!("class {} table not allocated", tid.raw()),
            ));
        };
        self.push_table_ptr(t, idx as usize);
        Ok(self.pop_i32())
    }

    pub(crate) fn optional_class_ptr(&mut self, tid: Option<TypeDefId>) -> LocalId {
        if let Some(t) = tid
            && self.m.is_scion()
        {
            return self.class_ptr(t).unwrap_or_else(|_| {
                self.i32c(0);
                self.pop_i32()
            });
        }
        match (
            tid.and_then(|t| self.m.statics.class_idx.get(&t).copied()),
            self.m.statics.classes,
        ) {
            (Some(idx), Some(t)) => {
                self.push_table_ptr(t, idx as usize);
            }
            _ => self.i32c(0),
        }
        self.pop_i32()
    }

    pub(crate) fn optional_enum_ptr(&mut self, tid: Option<TypeDefId>) -> LocalId {
        if let Some(t) = tid
            && let Some(sc_cell) = &self.m.scion
        {
            let (local_alloc, foreign_slot) = {
                let mut sc = sc_cell.borrow_mut();
                let sc = &mut *sc;
                if let Some(&ptr) = sc.baked.local_enums.get(&t) {
                    (Some(ptr.allocation()), None)
                } else {
                    let sym = sc.plan.foreign_type_symbol(&mut sc.arena, t);
                    (None, Some(sc.baked.intern_foreign_ptr(&mut sc.arena, sym)))
                }
            };
            if let Some(id) = local_alloc {
                self.inst(Inst::ArenaDataAddr { id, addend: 0 });
            } else {
                let id = foreign_slot.expect("checked");
                self.inst(Inst::ArenaDataAddr { id, addend: 0 });
                self.i(I::I32Load(mem(0, 2)));
            }
            return self.pop_i32();
        }
        match (
            tid.and_then(|t| self.m.statics.enum_idx.get(&t).copied()),
            self.m.statics.enums,
        ) {
            (Some(idx), Some(t)) => {
                self.push_table_ptr(t, idx as usize);
            }
            _ => self.i32c(0),
        }
        self.pop_i32()
    }

    pub(crate) fn interface_ptr_operand(&mut self, tid: TypeDefId) -> R<Operand> {
        if let Some(sc_cell) = &self.m.scion {
            let (local_alloc, foreign_slot) = {
                let mut sc = sc_cell.borrow_mut();
                let sc = &mut *sc;
                if let Some(&ptr) = sc.baked.local_interfaces.get(&tid) {
                    (Some(ptr.allocation()), None)
                } else {
                    let sym = sc.plan.foreign_type_symbol(&mut sc.arena, tid);
                    (None, Some(sc.baked.intern_foreign_ptr(&mut sc.arena, sym)))
                }
            };
            if let Some(id) = local_alloc {
                self.inst(Inst::ArenaDataAddr { id, addend: 0 });
            } else {
                let id = foreign_slot.expect("checked");
                self.inst(Inst::ArenaDataAddr { id, addend: 0 });
                self.i(I::I32Load(mem(0, 2)));
            }
            return Ok(Operand::Local(self.pop_i32()));
        }
        let Some(&idx) = self.m.statics.interface_idx.get(&tid) else {
            return Err(self.unsupported(
                "InterfacePtr",
                format!("interface {} not in static tables", tid.raw()),
            ));
        };
        let Some(t) = self.m.statics.interfaces else {
            return Err(self.unsupported(
                "InterfacePtr",
                format!("interface {} table not allocated", tid.raw()),
            ));
        };
        self.push_table_ptr(t, idx as usize);
        Ok(Operand::Local(self.pop_i32()))
    }

    pub(crate) fn type_ptr(&mut self, key: &TypeKey) -> LocalId {
        let idx = self.m.reach.static_types.index(key);
        if let Some(sc_cell) = &self.m.scion {
            let id = sc_cell.borrow().baked.types[idx].allocation();
            self.inst(Inst::ArenaDataAddr { id, addend: 0 });
            return self.pop_i32();
        }
        let t = self
            .m
            .statics
            .types
            .expect("static_types table always present");
        self.push_table_ptr(t, idx);
        self.pop_i32()
    }

    pub(crate) fn type_val(&mut self, key: &TypeKey) -> ValueLocal {
        let p = self.type_ptr(key);
        self.get(p);
        self.ptr_val(TAG_OBJ_TYPE.raw())
    }

    pub(crate) fn unknown_type_val(&mut self) -> ValueLocal {
        self.type_val(&TypeKey::Unknown)
    }

    /// The `RawFunctionObject` of `fid`, if it has one.
    pub(crate) fn raw_func_ptr(&mut self, fid: MirFuncId) -> Option<LocalId> {
        if let Some(sc_cell) = &self.m.scion {
            let (local_alloc, foreign_slot) = {
                let mut sc = sc_cell.borrow_mut();
                let sc = &mut *sc;
                if sc.plan.is_local_func(fid) {
                    (
                        sc.baked.local_functions.get(&fid).map(|p| p.allocation()),
                        None,
                    )
                } else {
                    let sym = sc.plan.foreign_func_symbol(&mut sc.arena, fid, false);
                    (None, Some(sc.baked.intern_foreign_ptr(&mut sc.arena, sym)))
                }
            };
            if let Some(id) = local_alloc {
                self.inst(Inst::ArenaDataAddr { id, addend: 0 });
                return Some(self.pop_i32());
            }
            if let Some(id) = foreign_slot {
                self.inst(Inst::ArenaDataAddr { id, addend: 0 });
                self.i(I::I32Load(mem(0, 2)));
                return Some(self.pop_i32());
            }
            return None;
        }
        let idx = *self.m.statics.raw_func_idx.get(&fid)?;
        let t = self.m.statics.funcs?;
        self.push_table_ptr(t, idx as usize);
        Some(self.pop_i32())
    }

    pub(crate) fn string_val(&mut self, s: &str) -> R<ValueLocal> {
        let idx = self.m.reach.strings.index(s);
        if let Some(sc_cell) = &self.m.scion {
            let sc = sc_cell.borrow();
            if let Some(&ro_id) = sc.baked.small_strings.get(&idx) {
                drop(sc);
                self.inst(Inst::ArenaRoAddr {
                    id: ro_id,
                    addend: 0,
                });
            } else if let Some(ptr) = sc.baked.strings.get(idx).copied().flatten() {
                let id = ptr.allocation();
                drop(sc);
                self.inst(Inst::ArenaDataAddr { id, addend: 0 });
            } else {
                drop(sc);
                return Err(self.unsupported("Constant::String", "string missing from scion"));
            }
            return Ok(self.ptr_val(TAG_OBJ_STRING.raw()));
        }
        if let Some(&seg) = self.m.statics.small_strings.get(&idx) {
            self.inst(Inst::DataAddr {
                segment: seg,
                offset: 0,
            });
        } else {
            let Some(&li) = self.m.statics.long_string_idx.get(&idx) else {
                return Err(self.unsupported("Constant::String", "string missing from tables"));
            };
            let t = self
                .m
                .statics
                .strings
                .expect("long string table allocated when long_string_idx is populated");
            self.push_table_ptr(t, li as usize);
        }
        Ok(self.ptr_val(TAG_OBJ_STRING.raw()))
    }

    /// Relocatable address operand for raw byte blob `bytes` (registered in `reach`).
    pub(crate) fn raw_bytes_operand(&mut self, bytes: &[u8]) -> R<Operand> {
        let Some(idx) = self.m.reach.raw_bytes.get(bytes) else {
            return Err(self.unsupported("RawBytes", "byte blob not registered in reach"));
        };
        if let Some(sc_cell) = &self.m.scion {
            let id = sc_cell.borrow().baked.raw_bytes[idx];
            return Ok(Operand::ArenaRoAddr { id, addend: 0 });
        }
        Ok(Operand::DataAddr {
            segment: self.m.statics.raw_bytes[idx],
            offset: 0,
        })
    }

    // ---- operands ----

    pub(crate) fn lower_operand(&mut self, op: &MOp) -> R<ValueLocal> {
        match op {
            MOp::Copy(p) | MOp::Move(p) => self.read_place(p),
            MOp::Constant(c) => self.lower_constant(c),
        }
    }

    pub(crate) fn lower_operand_val(&mut self, op: &MOp) -> R<Val> {
        match op {
            MOp::Constant(Constant::Int(n)) => {
                self.i64c(*n);
                Ok(Val::Int(self.pop_i64()))
            }
            MOp::Constant(Constant::Float(f)) => {
                self.i(I::F64Const((*f).into()));
                Ok(Val::Float(self.pop_f64()))
            }
            MOp::Constant(Constant::Bool(b)) => {
                self.i32c(i32::from(*b));
                Ok(Val::Bool(self.pop_i32()))
            }
            MOp::Copy(Place::Local(l)) | MOp::Move(Place::Local(l)) => Ok(self.read_local(*l)),
            _ => self.lower_operand(op).map(Val::Boxed),
        }
    }

    pub(crate) fn eval_i64(&mut self, op: &MOp) -> R<LocalId> {
        let v = self.lower_operand_val(op)?;
        if let Val::Int(l) = v {
            return Ok(l);
        }
        self.push_i64(v);
        Ok(self.pop_i64())
    }

    pub(crate) fn eval_f64(&mut self, op: &MOp) -> R<LocalId> {
        let v = self.lower_operand_val(op)?;
        if let Val::Float(l) = v {
            return Ok(l);
        }
        self.push_f64(v);
        Ok(self.pop_f64())
    }

    /// Truthiness of an operand as an `i32` 0/1 local.
    pub(crate) fn eval_bool(&mut self, op: &MOp) -> R<LocalId> {
        match op {
            MOp::Constant(Constant::Bool(b)) => self.i32c(i32::from(*b)),
            MOp::Constant(Constant::Int(n)) => self.i32c(i32::from(*n != 0)),
            MOp::Constant(Constant::Float(f)) => self.i32c(i32::from(*f != 0.0)),
            MOp::Constant(Constant::Null | Constant::OmittedArg) => self.i32c(0),
            MOp::Copy(Place::Local(l)) | MOp::Move(Place::Local(l))
                if !matches!(self.locals[l.0], Val::Boxed(_)) =>
            {
                let v = self.locals[l.0];
                if let Val::Bool(b) = v {
                    return Ok(b);
                }
                self.push_bool_payload(v);
            }
            _ => {
                let v = self.lower_operand(op)?;
                return Ok(self.truthy(v, op));
            }
        }
        Ok(self.pop_i32())
    }

    pub(crate) fn lower_constant(&mut self, c: &Constant) -> R<ValueLocal> {
        Ok(match c {
            Constant::Null => self.null_val(),
            Constant::OmittedArg => self.const_val(i64::from(TruncatedTypeTag::OMITTED.raw()), 0),
            Constant::Bool(b) => {
                self.const_val(i64::from(TruncatedTypeTag::BOOL.raw()), i64::from(*b))
            }
            Constant::Int(n) => self.const_val(i64::from(TruncatedTypeTag::INT.raw()), *n),
            Constant::Float(f) => self.const_val(
                i64::from(TruncatedTypeTag::FLOAT.raw()),
                f.to_bits().cast_signed(),
            ),
            Constant::String(s) => self.string_val(s)?,
            Constant::EnumVariant { enum_ref, index } => {
                if let Some(sc_cell) = &self.m.scion {
                    let (local_alloc, foreign_slot) = {
                        let mut sc = sc_cell.borrow_mut();
                        let sc = &mut *sc;
                        if let Some(&ptr) = sc.baked.local_variants.get(&(*enum_ref, *index)) {
                            (Some(ptr.allocation()), None)
                        } else {
                            let sym = sc.plan.foreign_enum_variant_symbol(
                                &mut sc.arena,
                                *enum_ref,
                                *index,
                            );
                            (None, Some(sc.baked.intern_foreign_ptr(&mut sc.arena, sym)))
                        }
                    };
                    if let Some(id) = local_alloc {
                        self.inst(Inst::ArenaDataAddr { id, addend: 0 });
                    } else {
                        let id = foreign_slot.expect("checked");
                        self.inst(Inst::ArenaDataAddr { id, addend: 0 });
                        self.i(I::I32Load(mem(0, 2)));
                    }
                    self.i(I::I64ExtendI32U);
                    let payload = self.pop_i64();
                    let full_tag = self.scion_type_tag_i64(*enum_ref);
                    let hdr = self.scion_truncated_tag_hdr(full_tag, TAG_TRUNC_ENUM.raw(), false);
                    let v = self.new_val();
                    self.get(hdr);
                    self.set(v.header);
                    self.get(payload);
                    self.set(v.payload);
                    v
                } else {
                    let Some(&vi) = self.m.statics.variant_idx.get(&(*enum_ref, *index)) else {
                        return Err(
                            self.unsupported("Constant::EnumVariant", "variant not in tables")
                        );
                    };
                    let t = self
                        .m
                        .statics
                        .variants
                        .expect("variant table allocated when variant_idx is populated");
                    self.push_table_ptr(t, vi as usize);
                    let tid = self.m.reloc.type_def(*enum_ref);
                    let tag = truncate_enum_tag(TypeTag::from_raw(nominal_type_tag(tid)));
                    self.ptr_val(tag.raw())
                }
            }
            Constant::Function(fid) => {
                let Some(p) = self.raw_func_ptr(*fid) else {
                    return Err(self.unsupported(
                        "Constant::Function",
                        format!("function FuncId({}) has no RawFunctionObject", fid.raw()),
                    ));
                };
                self.get(p);
                self.ptr_val(TAG_OBJ_FUNCTION.raw())
            }
            Constant::GenericFunction {
                func: fid,
                type_args,
            } => {
                let Some(p) = self.raw_func_ptr(*fid) else {
                    return Err(self.unsupported(
                        "Constant::GenericFunction",
                        format!("function FuncId({}) has no RawFunctionObject", fid.raw()),
                    ));
                };
                if type_args.is_empty() {
                    self.get(p);
                    self.ptr_val(TAG_OBJ_FUNCTION.raw())
                } else {
                    let mut tas = Vec::new();
                    for ty in type_args {
                        let key = template_to_type_key(ty.as_ty_template());
                        tas.push(self.type_val(&key));
                    }
                    let s = self.val_slice(&tas);
                    self.rt_out(
                        RtImport::AllocRealizedFunc,
                        &[
                            A::W,
                            A::P(Operand::Local(p)),
                            A::P(s),
                            A::P(Operand::I32(len32(tas.len()))),
                        ],
                    )?
                }
            }
            Constant::GlobalItem(gid) => {
                let g = self.globals_ptr();
                if self.m.is_scion() {
                    let addr = self.scion_global_addr(g, *gid);
                    self.load_val(addr, 0)
                } else {
                    let slot = self.m.reloc.global_slot(*gid);
                    self.load_val(g, u32_of(slot * VALUE_SIZE))
                }
            }
            Constant::GlobalInitializer(_) => {
                return Err(self.unsupported(
                    "Constant::GlobalInitializer",
                    "not usable as a runtime value",
                ));
            }
            Constant::Bigint(bi) => {
                if let Ok(n) = i64::try_from(bi) {
                    self.rt_out(RtImport::BigintFromI64, &[A::W, A::I64(Operand::I64(n))])?
                } else {
                    let le = bi.to_signed_bytes_le();
                    let a = self.raw_bytes_operand(&le)?;
                    self.rt_out(
                        RtImport::BigintFromLeBytes,
                        &[A::W, A::P(a), A::P(Operand::I32(len32(le.len())))],
                    )?
                }
            }
        })
    }

    // ---- rvalues ----

    #[allow(clippy::too_many_lines)]
    pub(crate) fn lower_rvalue(&mut self, rv: &Rvalue, dest: Option<&Place>) -> R<Val> {
        Ok(match rv {
            Rvalue::Use(op) | Rvalue::Narrow(op) | Rvalue::Widen(op) => {
                self.lower_operand_val(op)?
            }
            Rvalue::Take(Place::Local(l)) => self.read_local(*l),
            Rvalue::Take(p) => Val::Boxed(self.read_place(p)?),
            Rvalue::TraceHookSettings { .. } => Val::Boxed(self.null_val()),
            Rvalue::IsOmitted(place) => {
                let v = self.read_place(place)?;
                self.get(v.header);
                self.i(I::I32WrapI64);
                self.i32c(tt(TruncatedTypeTag::OMITTED));
                self.i(I::I32Eq);
                Val::Bool(self.pop_i32())
            }
            Rvalue::BinaryOp {
                op,
                kind,
                left,
                right,
            } => self.lower_binop(*op, *kind, left, right)?,
            Rvalue::UnaryOp { op, operand } => self.lower_unary(*op, operand)?,
            Rvalue::Convert { from, to, operand } => match (from, to) {
                (OperandKind::Int, OperandKind::Float) => {
                    let n = self.eval_i64(operand)?;
                    self.get(n);
                    self.i(I::F64ConvertI64S);
                    Val::Float(self.pop_f64())
                }
                (OperandKind::Int, OperandKind::Bigint) => {
                    let n = self.eval_i64(operand)?;
                    Val::Boxed(
                        self.rt_out(RtImport::BigintFromI64, &[A::W, A::I64(Operand::Local(n))])?,
                    )
                }
                _ => {
                    return Err(self.unsupported(
                        "Rvalue::Convert",
                        format!("unsupported conversion {from} -> {to}"),
                    ));
                }
            },
            Rvalue::ConcatStrings(ops) => {
                if ops.is_empty() {
                    return Ok(Val::Boxed(self.rt_out(
                        RtImport::AllocString,
                        &[A::W, A::P(Operand::I32(0)), A::P(Operand::I32(0))],
                    )?));
                }
                let mut vals = Vec::with_capacity(ops.len());
                for o in ops {
                    vals.push(self.lower_operand(o)?);
                }
                let acc = match vals.as_slice() {
                    [only] => *only,
                    [a, b] => self.rt_out(RtImport::StringConcat, &[A::W, A::V(*a), A::V(*b)])?,
                    many => {
                        let slice = self.val_slice(many);
                        self.rt_out(
                            RtImport::StringConcatMany,
                            &[A::W, A::P(slice), A::P(Operand::I32(len32(many.len())))],
                        )?
                    }
                };
                Val::Boxed(acc)
            }
            Rvalue::Array(elem_ty, elems) => {
                let et = self.eval_ty_template_val(elem_ty, "Rvalue::Array")?;
                let mut vals = Vec::new();
                for o in elems {
                    vals.push(self.lower_operand(o)?);
                }
                Val::Boxed(self.alloc_array_with(et, &vals)?)
            }
            Rvalue::Map(kt, vt, entries) => {
                let k = self.eval_ty_template_val(kt, "Rvalue::Map")?;
                let v = self.eval_ty_template_val(vt, "Rvalue::Map")?;
                let mut es = Vec::new();
                for (ko, vo) in entries {
                    let kv = self.lower_operand(ko)?;
                    let vv = self.lower_operand(vo)?;
                    es.push((kv, vv));
                }
                let kp = self.derived_ptr(k);
                let vp = self.derived_ptr(v);
                let map = self.rt_out(
                    RtImport::AllocMap,
                    &[
                        A::W,
                        A::P(Operand::I32(len32(es.len()))),
                        A::P(Operand::Local(kp)),
                        A::P(Operand::Local(vp)),
                    ],
                )?;
                let prim_keys =
                    matches!(kt, TyTemplate::String | TyTemplate::Int | TyTemplate::Bool);
                for (kv, vv) in es {
                    if prim_keys {
                        let _ = self.rt_out_check(
                            RtImport::MapSetPrim,
                            &[A::W, A::V(map), A::V(kv), A::V(vv)],
                        )?;
                    } else {
                        let _ = self.resumable_op(
                            RtImport::MapSet,
                            &[A::W, A::V(map), A::V(kv), A::V(vv)],
                        )?;
                    }
                }
                Val::Boxed(map)
            }
            Rvalue::Aggregate { kind, fields } => {
                Val::Boxed(self.lower_aggregate(kind, fields, dest)?)
            }
            Rvalue::Discriminant(place) => {
                let v = self.read_place(place)?;
                self.push_ptr(v);
                self.i(I::I64Load32U(mem(u32_of(ENUM_VARIANT_INDEX_OFFSET), 2)));
                Val::Int(self.pop_i64())
            }
            Rvalue::TypeTag(place) => {
                let v = self.read_place(place)?;
                Val::Int(self.type_tag_i64(v))
            }
            Rvalue::IsTypeTag { operand, tag } => {
                let v = self.lower_operand(operand)?;
                if *tag == typetag::PANIC {
                    self.get(v.header);
                    self.i64c(PANIC_BIT.cast_signed());
                    self.i(I::I64And);
                    self.i64c(0);
                    self.i(I::I64Ne);
                } else {
                    let t = self.type_tag_i64(v);
                    self.get(t);
                    self.i64c(*tag);
                    self.i(I::I64Eq);
                }
                Val::Bool(self.pop_i32())
            }
            Rvalue::IsType { operand, test } => {
                let v = self.lower_operand(operand)?;
                Val::Bool(self.type_test(v, test)?)
            }
            Rvalue::Len(place) => {
                let v = self.read_place(place)?;
                Val::Int(self.len_i64(v))
            }
            Rvalue::MakeClosure {
                lambda_idx,
                captures,
                type_arg_templates,
            } => Val::Boxed(self.make_closure(*lambda_idx, captures, type_arg_templates)?),
            Rvalue::MakeBoundMethod {
                func,
                receiver,
                frame,
            } => Val::Boxed(self.make_bound_method(*func, receiver, frame)?),
            Rvalue::VirtualFieldAccess {
                iface,
                receiver,
                field_index,
                ..
            } => {
                let recv = self.lower_operand(receiver)?;
                let ip = self.interface_ptr_operand(iface.name)?;
                let mut ia = Vec::new();
                for t in &iface.generics {
                    ia.push(self.eval_ty_template_val(t, "Rvalue::VirtualFieldAccess")?);
                }
                let s1 = self.val_slice(&ia);
                Val::Boxed(self.rt_out_check(
                    RtImport::VirtualFieldGet,
                    &[
                        A::W,
                        A::V(recv),
                        A::P(ip),
                        A::P(s1),
                        A::P(Operand::I32(len32(ia.len()))),
                        A::I32(Operand::I32(
                            i32::try_from(*field_index).unwrap_or(i32::MAX),
                        )),
                    ],
                )?)
            }
            Rvalue::LoadType { template, .. } => {
                Val::Boxed(self.eval_ty_template_val(template, "Rvalue::LoadType")?)
            }
            Rvalue::MakeGenericFunction {
                func,
                type_arg_templates,
            } => {
                let Some(p) = self.raw_func_ptr(*func) else {
                    return Err(self.unsupported(
                        "Rvalue::MakeGenericFunction",
                        format!("function FuncId({}) has no RawFunctionObject", func.raw()),
                    ));
                };
                if type_arg_templates.is_empty() {
                    self.get(p);
                    Val::Boxed(self.ptr_val(TAG_OBJ_FUNCTION.raw()))
                } else {
                    let mut tas = Vec::new();
                    for t in type_arg_templates {
                        tas.push(self.eval_ty_template_val(t, "Rvalue::MakeGenericFunction")?);
                    }
                    let s = self.val_slice(&tas);
                    Val::Boxed(self.rt_out(
                        RtImport::AllocRealizedFunc,
                        &[
                            A::W,
                            A::P(Operand::Local(p)),
                            A::P(s),
                            A::P(Operand::I32(len32(tas.len()))),
                        ],
                    )?)
                }
            }
            Rvalue::MakeGenericFunctionFromValue {
                value,
                type_arg_templates,
            } => {
                let v = self.lower_operand(value)?;
                if type_arg_templates.is_empty() {
                    Val::Boxed(v)
                } else {
                    let mut tas = Vec::new();
                    for t in type_arg_templates {
                        tas.push(
                            self.eval_ty_template_val(t, "Rvalue::MakeGenericFunctionFromValue")?,
                        );
                    }
                    let s = self.val_slice(&tas);
                    Val::Boxed(self.rt_out_check(
                        RtImport::SpecializeCallable,
                        &[A::W, A::V(v), A::P(s), A::P(Operand::I32(len32(tas.len())))],
                    )?)
                }
            }
            Rvalue::Uint8Array(bytes) => {
                let a = if bytes.is_empty() {
                    Operand::I32(0)
                } else {
                    self.raw_bytes_operand(bytes)?
                };
                Val::Boxed(self.rt_out(
                    RtImport::BytesFromRaw,
                    &[A::W, A::P(a), A::P(Operand::I32(len32(bytes.len())))],
                )?)
            }
            Rvalue::SatisfiesBound { ty, bound } => {
                let tv = self.lower_operand(ty)?;
                let tmpl = TyTemplate::Interface(
                    bound.name,
                    bound.generics.clone(),
                    bound.associated_types.clone(),
                );
                let bv = self.eval_ty_template_val(&tmpl, "Rvalue::SatisfiesBound")?;
                let r = self.rt_nocheck(RtImport::SatisfiesBound, &[A::W, A::V(tv), A::V(bv)]);
                Val::Bool(r[0])
            }
            Rvalue::MakeVirtualBoundMethod {
                iface,
                method,
                receiver,
                type_args,
            } => {
                let recv = self.lower_operand(receiver)?;
                let ip = self.interface_ptr_operand(iface.name)?;
                let midx = self.resolve_interface_method_index(iface.name, method)?;
                let mut ia = Vec::new();
                for t in &iface.generics {
                    ia.push(self.eval_ty_template_val(t, "Rvalue::MakeVirtualBoundMethod")?);
                }
                let mut tas = Vec::new();
                for t in type_args {
                    tas.push(self.eval_ty_template_val(t, "Rvalue::MakeVirtualBoundMethod")?);
                }
                let s1 = self.val_slice(&ia);
                let s2 = self.val_slice(&tas);
                Val::Boxed(self.rt_out_check(
                    RtImport::MakeVirtualBoundMethod,
                    &[
                        A::W,
                        A::V(recv),
                        A::P(ip),
                        A::P(s1),
                        A::P(Operand::I32(len32(ia.len()))),
                        A::I32(Operand::I32(midx.cast_signed())),
                        A::P(s2),
                        A::P(Operand::I32(len32(tas.len()))),
                    ],
                )?)
            }
            Rvalue::MakeVirtualFunction {
                self_ty,
                iface,
                method,
                type_args,
            } => {
                let st = self.eval_ty_template_val(self_ty, "Rvalue::MakeVirtualFunction")?;
                let ip = self.interface_ptr_operand(iface.name)?;
                let midx = self.resolve_interface_method_index(iface.name, method)?;
                let mut ia = Vec::new();
                for t in &iface.generics {
                    ia.push(self.eval_ty_template_val(t, "Rvalue::MakeVirtualFunction")?);
                }
                let mut tas = Vec::new();
                for o in type_args {
                    tas.push(self.lower_operand(o)?);
                }
                let s1 = self.val_slice(&ia);
                let s2 = self.val_slice(&tas);
                Val::Boxed(self.rt_out_check(
                    RtImport::MakeVirtualFunc,
                    &[
                        A::W,
                        A::V(st),
                        A::P(ip),
                        A::P(s1),
                        A::P(Operand::I32(len32(ia.len()))),
                        A::I32(Operand::I32(midx.cast_signed())),
                        A::P(s2),
                        A::P(Operand::I32(len32(tas.len()))),
                    ],
                )?)
            }
            Rvalue::Site(token) => {
                return Err(self.unsupported(
                    "Rvalue::Site",
                    format!("unresolved Rvalue::Site({token:?}) reached WASM lowering"),
                ));
            }
            Rvalue::PackageConst(slot) => {
                let pkg = baml_mir_linker::PackageIdx::new(slot.0);
                let pkg_arg = if let Some(sc_cell) = &self.m.scion {
                    let id = if pkg == self.m.program.root_package {
                        sc_cell.borrow().baked.own_package_id_slot
                    } else if let Some(&dep_slot) =
                        sc_cell.borrow().baked.dep_package_id_slots.get(&pkg)
                    {
                        dep_slot
                    } else {
                        return Err(self.unsupported(
                            "Rvalue::PackageConst",
                            format!("missing scion dependency package id slot for {pkg:?}"),
                        ));
                    };
                    self.inst(Inst::ArenaDataAddr { id, addend: 0 });
                    self.i(I::I32Load(mem(0, 2)));
                    Operand::Local(self.pop_i32())
                } else {
                    let idx = self.m.reloc.package(pkg);
                    Operand::I32(idx.cast_signed())
                };
                Val::Boxed(self.rt_out_check(RtImport::CurrentPackage, &[A::W, A::P(pkg_arg)])?)
            }
            Rvalue::Heap { op, args } => {
                let mut vals = Vec::new();
                for a in args {
                    vals.push(self.lower_operand(a)?);
                }
                Val::Boxed(self.lower_inline_heap_op(*op, args, &vals, dest)?)
            }
        })
    }

    /// Allocates an array initialized with `vals`.
    ///
    /// For non-empty literals fitting in the nursery TLAB (and not in
    /// `RuntimeProfile::Checked`), bump-allocates both `ArrayObject` and
    /// `ArrayStorageObject` inline with zero runtime calls or write barriers.
    pub(crate) fn alloc_array_with(
        &mut self,
        elem_ty: ValueLocal,
        vals: &[ValueLocal],
    ) -> R<ValueLocal> {
        let storage_size =
            ARRAY_STORAGE_DATA_OFFSET.saturating_add(vals.len().saturating_mul(VALUE_SIZE));
        let total_size = ARRAY_SIZE.saturating_add(storage_size);
        if !vals.is_empty()
            && self.m.options.profile != RuntimeProfile::Checked
            && total_size <= LARGE_OBJECT_THRESHOLD
        {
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
            self.i32c(len32(total_size));
            self.i(I::I32GeU);
            let fast = self.block();
            let slow = self.block();
            let merge = self.block();
            self.br_stack(fast, slow);

            self.switch_to(fast);
            self.worker();
            self.get(cur);
            self.i32c(len32(total_size));
            self.i(I::I32Add);
            self.i(I::I32Store(mem(
                u32_of(OS_WORKER_ALLOCATION_CURSOR_OFFSET),
                2,
            )));
            let arr_raw = self.new_derived();
            self.get(cur);
            self.set(arr_raw);
            let st_raw = self.new_derived();
            self.get(cur);
            self.i32c(len32(ARRAY_SIZE));
            self.i(I::I32Add);
            self.set(st_raw);

            // Initialize ArrayStorageObject at st_raw: header, capacity, inline elements.
            self.get(st_raw);
            self.i64c(i64::from(ObjectLayout::ArrayStorage as u8));
            self.i(I::I64Store(mem(0, 3)));
            self.get(st_raw);
            self.i64c(i64::try_from(vals.len()).expect("array literal len fits i64"));
            self.i(I::I64Store(mem(u32_of(ARRAY_STORAGE_CAPACITY_OFFSET), 3)));
            for (i, &v) in vals.iter().enumerate() {
                self.store_val_plain(
                    st_raw,
                    u32_of(ARRAY_STORAGE_DATA_OFFSET + i * VALUE_SIZE),
                    v,
                );
            }

            // Initialize ArrayObject at arr_raw: header, elem_ty, len, storage ptr.
            let ep = self.derived_ptr(elem_ty);
            self.get(arr_raw);
            self.i64c(i64::from(ObjectLayout::Array as u8));
            self.i(I::I64Store(mem(0, 3)));
            self.get(arr_raw);
            self.get(ep);
            self.i(I::I64ExtendI32U);
            self.i(I::I64Store(mem(u32_of(ARRAY_TY_OFFSET), 3)));
            self.get(arr_raw);
            self.i64c(i64::try_from(vals.len()).expect("array literal len fits i64"));
            self.i(I::I64Store(mem(u32_of(ARRAY_LEN_OFFSET), 3)));
            self.get(arr_raw);
            self.get(st_raw);
            self.i(I::I64ExtendI32U);
            self.i(I::I64Store(mem(u32_of(ARRAY_PTR_OFFSET), 3)));

            self.get(arr_raw);
            let fast_arr = self.ptr_val(TAG_OBJ_ARRAY.raw());
            self.assign_val(res, fast_arr);
            self.goto(merge);

            self.switch_to(slow);
            let slow_ep = self.derived_ptr(elem_ty);
            let slow_arr = self.rt_out(
                RtImport::AllocArray,
                &[
                    A::W,
                    A::P(Operand::I32(len32(vals.len()))),
                    A::P(Operand::Local(slow_ep)),
                ],
            )?;
            for &v in vals {
                let _ = self.rt_nocheck(RtImport::ArrayPush, &[A::W, A::V(slow_arr), A::V(v)]);
            }
            self.assign_val(res, slow_arr);
            self.goto(merge);

            self.switch_to(merge);
            return Ok(res);
        }

        let ep = self.derived_ptr(elem_ty);
        let arr = self.rt_out(
            RtImport::AllocArray,
            &[
                A::W,
                A::P(Operand::I32(len32(vals.len()))),
                A::P(Operand::Local(ep)),
            ],
        )?;
        for &v in vals {
            let _ = self.rt_nocheck(RtImport::ArrayPush, &[A::W, A::V(arr), A::V(v)]);
        }
        Ok(arr)
    }

    // ---- operators ----

    /// Emits a runtime trap and transfers the exception; continues in a new
    /// (unreachable-from-here) block.
    fn trap(&mut self, trap: RtTrap, a0: LocalId, a1: Operand) {
        let _ = self.rt_nocheck(
            RtImport::Trap,
            &[
                A::W,
                A::I32(Operand::I32(i32::from(trap as u8))),
                A::I64(Operand::Local(a0)),
                A::I64(a1),
            ],
        );
        self.unwind_transfer();
    }

    #[allow(clippy::too_many_lines)]
    fn lower_binop(&mut self, op: BinOp, kind: OperandKind, left: &MOp, right: &MOp) -> R<Val> {
        match kind {
            OperandKind::Int => {
                let l = self.eval_i64(left)?;
                if matches!(op, BinOp::Shl | BinOp::Shr)
                    && let MOp::Constant(Constant::Int(k)) = right
                    && (0..64).contains(k)
                {
                    self.get(l);
                    self.i64c(*k);
                    self.i(if op == BinOp::Shl {
                        I::I64Shl
                    } else {
                        I::I64ShrS
                    });
                    return Ok(Val::Int(self.pop_i64()));
                }
                let r = self.eval_i64(right)?;
                let simple = match op {
                    BinOp::Add => Some(I::I64Add),
                    BinOp::Sub => Some(I::I64Sub),
                    BinOp::Mul => Some(I::I64Mul),
                    BinOp::BitAnd => Some(I::I64And),
                    BinOp::BitOr => Some(I::I64Or),
                    BinOp::BitXor => Some(I::I64Xor),
                    _ => None,
                };
                if let Some(ins) = simple {
                    self.get(l);
                    self.get(r);
                    self.i(ins);
                    return Ok(Val::Int(self.pop_i64()));
                }
                let cmp = match op {
                    BinOp::Eq => Some(I::I64Eq),
                    BinOp::Ne => Some(I::I64Ne),
                    BinOp::Lt => Some(I::I64LtS),
                    BinOp::Le => Some(I::I64LeS),
                    BinOp::Gt => Some(I::I64GtS),
                    BinOp::Ge => Some(I::I64GeS),
                    _ => None,
                };
                if let Some(ins) = cmp {
                    self.get(l);
                    self.get(r);
                    self.i(ins);
                    return Ok(Val::Bool(self.pop_i32()));
                }
                let res = self.new_i64();
                match op {
                    BinOp::Shl | BinOp::Shr => {
                        self.get(r);
                        self.i64c(0);
                        self.i(I::I64LtS);
                        let neg = self.block();
                        let ok = self.block();
                        self.br_stack(neg, ok);
                        self.switch_to(neg);
                        self.trap(RtTrap::NegativeBitShift, r, Operand::I64(0));
                        self.switch_to(ok);
                        self.get(r);
                        self.i64c(64);
                        self.i(I::I64LtU);
                        let sh = self.block();
                        let sat = self.block();
                        let merge = self.block();
                        self.br_stack(sh, sat);
                        self.switch_to(sh);
                        self.get(l);
                        self.get(r);
                        self.i(if op == BinOp::Shl {
                            I::I64Shl
                        } else {
                            I::I64ShrS
                        });
                        self.set(res);
                        self.goto(merge);
                        self.switch_to(sat);
                        if op == BinOp::Shl {
                            self.i64c(0);
                        } else {
                            self.get(l);
                            self.i64c(63);
                            self.i(I::I64ShrS);
                        }
                        self.set(res);
                        self.goto(merge);
                        self.switch_to(merge);
                    }
                    BinOp::Div | BinOp::Mod => {
                        self.get(r);
                        self.i(I::I64Eqz);
                        let zero = self.block();
                        let nz = self.block();
                        self.br_stack(zero, nz);
                        self.switch_to(zero);
                        self.trap(RtTrap::DivisionByZero, l, Operand::I64(0));
                        self.switch_to(nz);
                        self.get(l);
                        self.i64c(i64::MIN);
                        self.i(I::I64Eq);
                        self.get(r);
                        self.i64c(-1);
                        self.i(I::I64Eq);
                        self.i(I::I32And);
                        let ovf = self.block();
                        let norm = self.block();
                        let merge = self.block();
                        self.br_stack(ovf, norm);
                        self.switch_to(ovf);
                        self.i64c(if op == BinOp::Div { i64::MIN } else { 0 });
                        self.set(res);
                        self.goto(merge);
                        self.switch_to(norm);
                        self.get(l);
                        self.get(r);
                        self.i(if op == BinOp::Div {
                            I::I64DivS
                        } else {
                            I::I64RemS
                        });
                        self.set(res);
                        self.goto(merge);
                        self.switch_to(merge);
                    }
                    _ => unreachable!("all int operators handled"),
                }
                Ok(Val::Int(res))
            }
            OperandKind::Float => {
                let l = self.eval_f64(left)?;
                let r = self.eval_f64(right)?;
                let arith = match op {
                    BinOp::Add => Some(I::F64Add),
                    BinOp::Sub => Some(I::F64Sub),
                    BinOp::Mul => Some(I::F64Mul),
                    BinOp::Div => Some(I::F64Div),
                    _ => None,
                };
                if let Some(ins) = arith {
                    self.get(l);
                    self.get(r);
                    self.i(ins);
                    return Ok(Val::Float(self.pop_f64()));
                }
                if op == BinOp::Mod {
                    let res = self.rt_inline(
                        RtImport::Fmod,
                        &[A::F64(Operand::Local(l)), A::F64(Operand::Local(r))],
                    );
                    return Ok(Val::Float(res[0]));
                }
                // BAML float order: reflexive (NaN == NaN), NaN above every
                // number, -0.0 == 0.0.
                let nan = |s: &mut Self, x: LocalId| {
                    s.get(x);
                    s.get(x);
                    s.i(I::F64Ne);
                };
                match op {
                    BinOp::Eq => {
                        self.get(l);
                        self.get(r);
                        self.i(I::F64Eq);
                        nan(self, l);
                        nan(self, r);
                        self.i(I::I32And);
                        self.i(I::I32Or);
                    }
                    BinOp::Ne => {
                        self.get(l);
                        self.get(r);
                        self.i(I::F64Ne);
                        nan(self, l);
                        nan(self, r);
                        self.i(I::I32And);
                        self.i(I::I32Eqz);
                        self.i(I::I32And);
                    }
                    BinOp::Lt => {
                        self.get(l);
                        self.get(r);
                        self.i(I::F64Lt);
                        nan(self, l);
                        self.i(I::I32Eqz);
                        nan(self, r);
                        self.i(I::I32And);
                        self.i(I::I32Or);
                    }
                    BinOp::Le => {
                        self.get(l);
                        self.get(r);
                        self.i(I::F64Le);
                        nan(self, r);
                        self.i(I::I32Or);
                    }
                    BinOp::Gt => {
                        self.get(l);
                        self.get(r);
                        self.i(I::F64Gt);
                        nan(self, l);
                        nan(self, r);
                        self.i(I::I32Eqz);
                        self.i(I::I32And);
                        self.i(I::I32Or);
                    }
                    BinOp::Ge => {
                        self.get(l);
                        self.get(r);
                        self.i(I::F64Ge);
                        nan(self, l);
                        self.i(I::I32Or);
                    }
                    _ => return Err(self.unsupported("BinaryOp(Float)", format!("{op:?}"))),
                }
                Ok(Val::Bool(self.pop_i32()))
            }
            OperandKind::Bool => {
                let l = self.eval_bool(left)?;
                let r = self.eval_bool(right)?;
                self.get(l);
                self.get(r);
                match op {
                    BinOp::Eq => self.i(I::I32Eq),
                    BinOp::Ne => self.i(I::I32Ne),
                    _ => return Err(self.unsupported("BinaryOp(Bool)", format!("{op:?}"))),
                }
                Ok(Val::Bool(self.pop_i32()))
            }
            OperandKind::String => {
                let l = self.lower_operand(left)?;
                let r = self.lower_operand(right)?;
                match op {
                    BinOp::Add => Ok(Val::Boxed(
                        self.rt_out(RtImport::StringConcat, &[A::W, A::V(l), A::V(r)])?,
                    )),
                    BinOp::Eq | BinOp::Ne => {
                        let eq = self.rt_inline(RtImport::StringEq, &[A::V(l), A::V(r)])[0];
                        self.get(eq);
                        if op == BinOp::Ne {
                            self.i(I::I32Eqz);
                        } else {
                            self.i32c(0);
                            self.i(I::I32Ne);
                        }
                        Ok(Val::Bool(self.pop_i32()))
                    }
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let ord = self.rt_inline(RtImport::StringCmp, &[A::V(l), A::V(r)])[0];
                        self.cmp_ord(ord, op);
                        Ok(Val::Bool(self.pop_i32()))
                    }
                    _ => Err(self.unsupported("BinaryOp(String)", format!("{op:?}"))),
                }
            }
            OperandKind::Bigint => {
                let l = self.lower_operand(left)?;
                let r = self.lower_operand(right)?;
                let code = match op {
                    BinOp::Add => Some(BigintOp::Add),
                    BinOp::Sub => Some(BigintOp::Sub),
                    BinOp::Mul => Some(BigintOp::Mul),
                    BinOp::Div => Some(BigintOp::Div),
                    BinOp::Mod => Some(BigintOp::Mod),
                    BinOp::BitAnd => Some(BigintOp::BitAnd),
                    BinOp::BitOr => Some(BigintOp::BitOr),
                    BinOp::BitXor => Some(BigintOp::BitXor),
                    BinOp::Shl => Some(BigintOp::Shl),
                    BinOp::Shr => Some(BigintOp::Shr),
                    _ => None,
                };
                if let Some(code) = code {
                    let args = [
                        A::W,
                        A::I32(Operand::I32(i32::from(code as u8))),
                        A::V(l),
                        A::V(r),
                    ];
                    let v = if matches!(op, BinOp::Div | BinOp::Mod | BinOp::Shl | BinOp::Shr) {
                        self.rt_out_check(RtImport::BigintBinop, &args)?
                    } else {
                        self.rt_out(RtImport::BigintBinop, &args)?
                    };
                    return Ok(Val::Boxed(v));
                }
                let ord = self.rt_inline(RtImport::BigintCmp, &[A::V(l), A::V(r)])[0];
                self.cmp_ord(ord, op);
                Ok(Val::Bool(self.pop_i32()))
            }
        }
    }

    /// Pushes `ord <op> 0` for an `i64` ordering.
    fn cmp_ord(&mut self, ord: LocalId, op: BinOp) {
        self.get(ord);
        self.i64c(0);
        self.i(match op {
            BinOp::Eq => I::I64Eq,
            BinOp::Ne => I::I64Ne,
            BinOp::Lt => I::I64LtS,
            BinOp::Le => I::I64LeS,
            BinOp::Gt => I::I64GtS,
            _ => I::I64GeS,
        });
    }

    /// Truthiness of a value (`i32` local).
    pub(crate) fn truthy(&mut self, v: ValueLocal, operand: &MOp) -> LocalId {
        let known = match operand {
            MOp::Constant(Constant::Bool(_) | Constant::Int(_)) => Some(RuntimeTy::Int),
            MOp::Constant(Constant::Float(_)) => Some(RuntimeTy::Float),
            MOp::Copy(p) | MOp::Move(p) => match self.static_place_ty(p) {
                Some(RuntimeTy::Bool | RuntimeTy::Int) => Some(RuntimeTy::Int),
                Some(RuntimeTy::Float) => Some(RuntimeTy::Float),
                _ => None,
            },
            MOp::Constant(_) => None,
        };
        match known {
            Some(RuntimeTy::Float) => {
                self.get(v.payload);
                self.i(I::F64ReinterpretI64);
                self.i(I::F64Const(0.0f64.into()));
                self.i(I::F64Ne);
                return self.pop_i32();
            }
            Some(_) => {
                self.get(v.payload);
                self.i64c(0);
                self.i(I::I64Ne);
                return self.pop_i32();
            }
            None => {}
        }
        let res = self.new_i32();
        let tid = self.new_i32();
        self.get(v.header);
        self.i(I::I32WrapI64);
        self.set(tid);
        let merge = self.block();
        let falsy = self.block();
        let chk_scalar = self.block();
        let scalar = self.block();
        let chk_float = self.block();
        let float = self.block();
        let obj = self.block();
        self.get(tid);
        self.i32c(tt(TruncatedTypeTag::NULL));
        self.i(I::I32Eq);
        self.get(tid);
        self.i32c(tt(TruncatedTypeTag::OMITTED));
        self.i(I::I32Eq);
        self.i(I::I32Or);
        self.br_stack(falsy, chk_scalar);
        self.switch_to(falsy);
        self.i32c(0);
        self.set(res);
        self.goto(merge);
        self.switch_to(chk_scalar);
        self.get(tid);
        self.i32c(tt(TruncatedTypeTag::BOOL));
        self.i(I::I32Eq);
        self.get(tid);
        self.i32c(tt(TruncatedTypeTag::INT));
        self.i(I::I32Eq);
        self.i(I::I32Or);
        self.br_stack(scalar, chk_float);
        self.switch_to(scalar);
        self.get(v.payload);
        self.i64c(0);
        self.i(I::I64Ne);
        self.set(res);
        self.goto(merge);
        self.switch_to(chk_float);
        self.get(tid);
        self.i32c(tt(TruncatedTypeTag::FLOAT));
        self.i(I::I32Eq);
        self.br_stack(float, obj);
        self.switch_to(float);
        self.get(v.payload);
        self.i(I::F64ReinterpretI64);
        self.i(I::F64Const(0.0f64.into()));
        self.i(I::F64Ne);
        self.set(res);
        self.goto(merge);
        self.switch_to(obj);
        let t = self.rt_inline(RtImport::IsTruthy, &[A::V(v)])[0];
        self.get(t);
        self.set(res);
        self.goto(merge);
        self.switch_to(merge);
        res
    }

    fn lower_unary(&mut self, op: UnaryOp, operand: &MOp) -> R<Val> {
        let f64_op = |s: &mut Self, ins: I<'static>| -> R<Val> {
            let f = s.eval_f64(operand)?;
            s.get(f);
            s.i(ins);
            Ok(Val::Float(s.pop_f64()))
        };
        match op {
            UnaryOp::Not => {
                let t = self.eval_bool(operand)?;
                self.get(t);
                self.i(I::I32Eqz);
                Ok(Val::Bool(self.pop_i32()))
            }
            UnaryOp::Truthy => Ok(Val::Bool(self.eval_bool(operand)?)),
            UnaryOp::Neg(OperandKind::Int) => {
                let p = self.eval_i64(operand)?;
                self.i64c(0);
                self.get(p);
                self.i(I::I64Sub);
                Ok(Val::Int(self.pop_i64()))
            }
            UnaryOp::Neg(OperandKind::Float) => f64_op(self, I::F64Neg),
            UnaryOp::Neg(OperandKind::Bigint) => {
                let v = self.lower_operand(operand)?;
                Ok(Val::Boxed(
                    self.rt_out(RtImport::BigintNeg, &[A::W, A::V(v)])?,
                ))
            }
            UnaryOp::Neg(other) => Err(self.unsupported("UnaryOp::Neg", format!("{other}"))),
            UnaryOp::FloatAbs => f64_op(self, I::F64Abs),
            UnaryOp::FloatSqrt => f64_op(self, I::F64Sqrt),
            UnaryOp::FloatFloor => f64_op(self, I::F64Floor),
            UnaryOp::FloatCeil => f64_op(self, I::F64Ceil),
            UnaryOp::FloatTrunc => f64_op(self, I::F64Trunc),
            UnaryOp::FloatTruncToInt => {
                let f = self.eval_f64(operand)?;
                self.get(f);
                self.i(I::I64TruncSatF64S);
                Ok(Val::Int(self.pop_i64()))
            }
            UnaryOp::IntClz | UnaryOp::IntCtz | UnaryOp::IntPopcnt => {
                let p = self.eval_i64(operand)?;
                self.get(p);
                self.i(match op {
                    UnaryOp::IntClz => I::I64Clz,
                    UnaryOp::IntCtz => I::I64Ctz,
                    _ => I::I64Popcnt,
                });
                Ok(Val::Int(self.pop_i64()))
            }
        }
    }

    // ---- type tags and tests ----

    /// The `baml_type::typetag` of any value.
    pub(crate) fn type_tag_i64(&mut self, v: ValueLocal) -> LocalId {
        let res = self.new_i64();
        let tid = self.new_i32();
        self.get(v.header);
        self.i(I::I32WrapI64);
        self.set(tid);
        let obj = self.block();
        let imm = self.block();
        let inst = self.block();
        let other = self.block();
        let merge = self.block();
        self.get(tid);
        self.i32c(tt(TruncatedTypeTag::OMITTED));
        self.i(I::I32GtU);
        self.br_stack(obj, imm);

        self.switch_to(imm);
        self.i64c(typetag::UNKNOWN);
        self.set(res);
        for (rt, mt) in [
            (TruncatedTypeTag::NULL, typetag::NULL),
            (TruncatedTypeTag::BOOL, typetag::BOOL),
            (TruncatedTypeTag::INT, typetag::INT),
            (TruncatedTypeTag::FLOAT, typetag::FLOAT),
        ] {
            self.i64c(mt);
            self.get(res);
            self.get(tid);
            self.i32c(tt(rt));
            self.i(I::I32Eq);
            self.i(I::Select);
            self.set(res);
        }
        self.goto(merge);

        self.switch_to(obj);
        let layout = self.new_i32();
        self.push_ptr(v);
        self.i(I::I32Load8U(mem(u32_of(OBJECT_HEADER_LAYOUT_OFFSET), 0)));
        self.set(layout);
        self.get(layout);
        self.i32c(i32::from(ObjectLayout::Instance as u8));
        self.i(I::I32Eq);
        self.get(layout);
        self.i32c(i32::from(ObjectLayout::RustInstance as u8));
        self.i(I::I32Eq);
        self.i(I::I32Or);
        self.br_stack(inst, other);

        self.switch_to(inst);
        let raw = self.new_i64();
        self.push_ptr(v);
        self.i(I::I64Load(mem(u32_of(INSTANCE_TYPE_TAG_OFFSET), 3)));
        self.set(raw);
        self.i64c(typetag::UNKNOWN);
        self.get(raw);
        self.get(raw);
        self.i(I::I64Eqz);
        self.i(I::Select);
        self.set(res);
        self.goto(merge);

        self.switch_to(other);
        self.i64c(typetag::UNKNOWN);
        self.set(res);
        for (ol, mt) in [
            (ObjectLayout::String, typetag::STRING),
            (ObjectLayout::SmallString, typetag::STRING),
            (ObjectLayout::StringSlice, typetag::STRING),
            (ObjectLayout::EnumVariant, typetag::ENUM),
            (ObjectLayout::Array, typetag::LIST),
            (ObjectLayout::Map, typetag::MAP),
            (ObjectLayout::Closure, typetag::FUNCTION),
            (ObjectLayout::BoundMethod, typetag::FUNCTION),
            (ObjectLayout::RawFunction, typetag::FUNCTION),
            (ObjectLayout::RealizedFunction, typetag::FUNCTION),
            (ObjectLayout::HostClosure, typetag::FUNCTION),
            (ObjectLayout::Future, typetag::FUTURE),
            (ObjectLayout::Type, typetag::TYPE),
            (ObjectLayout::Bytes, typetag::UINT8ARRAY),
            (ObjectLayout::BigInt, typetag::BIGINT),
            (ObjectLayout::Tuple, typetag::TUPLE),
        ] {
            self.i64c(mt);
            self.get(res);
            self.get(layout);
            self.i32c(i32::from(ol as u8));
            self.i(I::I32Eq);
            self.i(I::Select);
            self.set(res);
        }
        self.goto(merge);
        self.switch_to(merge);
        res
    }

    /// Materializes a type template as a `TYPE` value.
    pub(crate) fn eval_ty_template_val(
        &mut self,
        tmpl: &TyTemplate,
        construct: &str,
    ) -> R<ValueLocal> {
        if let TyTemplate::TypeArgRef(slot) = tmpl {
            let idx = *slot as usize;
            let Some(&v) = self.type_args.get(idx) else {
                return Err(self.unsupported(
                    construct,
                    format!(
                        "TypeArgRef({idx}) out of bounds for frame type_arity {}",
                        self.type_args.len()
                    ),
                ));
            };
            return Ok(v);
        }
        let type_args = self.type_args.clone();
        self.eval_compound_ty_template(tmpl, &type_args)
    }

    /// The type that `tmpl`, from the signature of a callee, stands for in a
    /// call with `type_args`.
    pub(crate) fn eval_callee_ty_template(
        &mut self,
        tmpl: &TyTemplate,
        type_args: &[ValueLocal],
    ) -> R<ValueLocal> {
        if let TyTemplate::TypeArgRef(slot) = tmpl {
            return Ok(type_args[*slot as usize]);
        }
        self.eval_compound_ty_template(tmpl, type_args)
    }

    fn eval_compound_ty_template(
        &mut self,
        tmpl: &TyTemplate,
        tas: &[ValueLocal],
    ) -> R<ValueLocal> {
        let key = template_to_type_key(tmpl);
        if !tmpl.is_fully_concrete() {
            let local_idx = self.m.reach.static_types.index(&key);
            let ty_idx_arg = if let Some(sc_cell) = &self.m.scion {
                let slot = {
                    let mut sc = sc_cell.borrow_mut();
                    let sc = &mut *sc;
                    let desc_id = sc.baked.type_desc_ids[local_idx];
                    sc.baked.intern_own_type_index(&mut sc.arena, desc_id)
                };
                self.inst(Inst::ArenaDataAddr {
                    id: slot,
                    addend: 0,
                });
                self.i(I::I32Load(mem(0, 2)));
                Operand::Local(self.pop_i32())
            } else {
                let ty_idx = local_idx + self.m.reloc.type_index_base as usize;
                Operand::I32(len32(ty_idx))
            };
            let s = self.val_slice(tas);
            return self.rt_out(
                RtImport::EvalTypeTemplate,
                &[
                    A::W,
                    A::P(ty_idx_arg),
                    A::P(s),
                    A::P(Operand::I32(len32(tas.len()))),
                ],
            );
        }
        Ok(self.type_val(&key))
    }

    /// Inline check that `v` is a live heap object whose `ObjectHeader::layout`
    /// is one of `layouts` (zero runtime call, avoiding `baml_rt_is_type`).
    fn inline_layout_test(&mut self, v: ValueLocal, layouts: &[ObjectLayout]) -> LocalId {
        let res = self.new_i32();
        let obj_bb = self.block();
        let done_bb = self.block();

        self.i32c(0);
        self.set(res);
        // `is_object`: `(header as u32) > OMITTED` and `payload != 0`.
        self.get(v.header);
        self.i(I::I32WrapI64);
        self.i32c(tt(TruncatedTypeTag::OMITTED));
        self.i(I::I32GtU);
        self.get(v.payload);
        self.i(I::I32WrapI64);
        self.i(I::I32Eqz);
        self.i(I::I32Eqz);
        self.i(I::I32And);
        let cond = self.pop_i32();
        self.term(crate::ir::Terminator::Branch {
            cond,
            then_block: obj_bb,
            else_block: done_bb,
        });

        self.cur = obj_bb;
        let layout = self.new_i32();
        self.push_ptr(v);
        self.i(I::I32Load8U(mem(u32_of(OBJECT_HEADER_LAYOUT_OFFSET), 0)));
        self.set(layout);
        for (idx, &ol) in layouts.iter().enumerate() {
            self.get(layout);
            self.i32c(i32::from(ol as u8));
            self.i(I::I32Eq);
            if idx > 0 {
                self.i(I::I32Or);
            }
        }
        self.set(res);
        self.goto(done_bb);

        self.cur = done_bb;
        res
    }

    /// A type test as an `i32` local.
    pub(crate) fn type_test(&mut self, v: ValueLocal, test: &TypeTest) -> R<LocalId> {
        if let TypeTest::Template(tmpl) = test {
            let expected = match tmpl {
                TyTemplate::Unknown => {
                    self.i32c(1);
                    return Ok(self.pop_i32());
                }
                TyTemplate::Never => {
                    self.i32c(0);
                    return Ok(self.pop_i32());
                }
                TyTemplate::Null => Some(TruncatedTypeTag::NULL),
                TyTemplate::Bool => Some(TruncatedTypeTag::BOOL),
                TyTemplate::Int => Some(TruncatedTypeTag::INT),
                TyTemplate::Float => Some(TruncatedTypeTag::FLOAT),
                TyTemplate::String => {
                    return Ok(self.inline_layout_test(
                        v,
                        &[
                            ObjectLayout::SmallString,
                            ObjectLayout::String,
                            ObjectLayout::StringSlice,
                        ],
                    ));
                }
                TyTemplate::Uint8Array => {
                    return Ok(self.inline_layout_test(v, &[ObjectLayout::Bytes]));
                }
                TyTemplate::Bigint => {
                    return Ok(self.inline_layout_test(v, &[ObjectLayout::BigInt]));
                }
                TyTemplate::Type => {
                    return Ok(self.inline_layout_test(v, &[ObjectLayout::Type]));
                }
                _ => None,
            };
            if let Some(e) = expected {
                self.get(v.header);
                self.i(I::I32WrapI64);
                self.i32c(tt(e));
                self.i(I::I32Eq);
                return Ok(self.pop_i32());
            }
        }
        let ty = match test {
            TypeTest::Class { class, args } => {
                if args.is_empty() {
                    Operand::Local(self.type_ptr(&TypeKey::Class(*class, Vec::new())))
                } else {
                    let tmpl = TyTemplate::Class(*class, args.clone().into_boxed_slice());
                    let tv = self.eval_ty_template_val(&tmpl, "TypeTest::Class")?;
                    Operand::Local(self.derived_ptr(tv))
                }
            }
            TypeTest::Enum(id) => Operand::Local(self.type_ptr(&TypeKey::Enum(*id))),
            TypeTest::Template(tmpl) => {
                let tv = self.eval_ty_template_val(tmpl, "TypeTest::Template")?;
                Operand::Local(self.derived_ptr(tv))
            }
        };
        Ok(self.rt_inline(RtImport::IsType, &[A::W, A::V(v), A::P(ty)])[0])
    }

    /// `len` of an array, map, tuple, bytes, or string.
    pub(crate) fn len_i64(&mut self, v: ValueLocal) -> LocalId {
        let res = self.new_i64();
        let layout = self.new_i32();
        self.push_ptr(v);
        self.i(I::I32Load8U(mem(u32_of(OBJECT_HEADER_LAYOUT_OFFSET), 0)));
        self.set(layout);
        let merge = self.block();
        for (ol, off, wide) in [
            (ObjectLayout::Array, bex2_abi::ARRAY_LEN_OFFSET, true),
            (ObjectLayout::Map, bex2_abi::MAP_LEN_OFFSET, false),
            (ObjectLayout::Tuple, bex2_abi::TUPLE_LEN_OFFSET, false),
            (ObjectLayout::Bytes, bex2_abi::BYTES_LEN_OFFSET, true),
        ] {
            let hit = self.block();
            let next = self.block();
            self.get(layout);
            self.i32c(i32::from(ol as u8));
            self.i(I::I32Eq);
            self.br_stack(hit, next);
            self.switch_to(hit);
            self.push_ptr(v);
            if wide {
                self.i(I::I64Load(mem(u32_of(off), 3)));
            } else {
                self.i(I::I64Load32U(mem(u32_of(off), 2)));
            }
            self.set(res);
            self.goto(merge);
            self.switch_to(next);
        }
        let s = self.rt_inline(RtImport::StringLen, &[A::V(v)])[0];
        self.get(s);
        self.set(res);
        self.goto(merge);
        self.switch_to(merge);
        res
    }

    pub(crate) fn resolve_interface_method_index(&self, iface: TypeDefId, method: &str) -> R<u32> {
        let (_, td) = self.m.program.type_def(iface);
        let LocalTypeDecl::Interface(decl) = &td.decl else {
            return Err(self.unsupported(
                "Terminator::VirtualCall",
                format!("TypeDefId({}) is not an interface", iface.raw()),
            ));
        };
        decl.methods
            .iter()
            .position(|m| m.name.as_str() == method)
            .map(|i| u32::try_from(i).expect("method index fits u32"))
            .ok_or_else(|| {
                self.unsupported(
                    "Terminator::VirtualCall",
                    format!("method `{method}` not found on interface `{}`", td.name),
                )
            })
    }
}

impl FnCx<'_, '_> {
    /// `MakeClosure`: `baml_rt_alloc_closure(trampoline, raw_fn, 0, type
    /// args, captures)`.
    fn make_closure(
        &mut self,
        lambda_idx: usize,
        captures: &[MOp],
        templates: &[TyTemplate],
    ) -> R<ValueLocal> {
        let (root, mut path) = match &self.spec.key {
            CompiledFuncKey::Lambda { root, path } => (*root, path.clone()),
            key => (key.root(), Vec::new()),
        };
        path.push(lambda_idx);
        let reach = self.m.reach;
        let Some(cfid) = reach.lambda_func_id(root, &path) else {
            return Err(self.unsupported(
                "Rvalue::MakeClosure",
                format!("lambda {path:?} not found in reachable set"),
            ));
        };
        let lam = &reach.funcs[cfid.as_usize()];
        let Some(&tramp) = self.m.trampolines.get(&cfid) else {
            return Err(self.unsupported("Rvalue::MakeClosure", "lambda has no trampoline"));
        };
        let mut caps = Vec::new();
        for c in captures {
            caps.push(self.lower_operand(c)?);
        }
        let mut tas = Vec::new();
        if lam.type_arity > 0 {
            let from_templates = !templates.is_empty();
            let available = if from_templates {
                templates.len()
            } else {
                self.type_args.len()
            };
            if available < lam.required_incoming_type_args {
                return Err(self.unsupported(
                    "Rvalue::MakeClosure",
                    format!(
                        "closure expects at least {} type argument(s), got {available}",
                        lam.required_incoming_type_args
                    ),
                ));
            }
            let mut unknown = None;
            for i in 0..lam.type_arity {
                let v = if from_templates {
                    match templates.get(i) {
                        Some(t) => self.eval_ty_template_val(t, "Rvalue::MakeClosure")?,
                        None => *unknown.get_or_insert_with(|| self.unknown_type_val()),
                    }
                } else {
                    match self.type_args.get(i) {
                        Some(&v) => v,
                        None => *unknown.get_or_insert_with(|| self.unknown_type_val()),
                    }
                };
                tas.push(v);
            }
        }
        let raw = if let Some(sc_cell) = &self.m.scion {
            let alloc = sc_cell
                .borrow()
                .baked
                .local_lambdas
                .get(&cfid)
                .map(|p| p.allocation());
            if let Some(id) = alloc {
                self.inst(Inst::ArenaDataAddr { id, addend: 0 });
            } else {
                self.i32c(0);
            }
            self.pop_i32()
        } else {
            match (
                self.m.statics.lambda_func_idx.get(&cfid).copied(),
                self.m.statics.funcs,
            ) {
                (Some(idx), Some(t)) => {
                    self.push_table_ptr(t, idx as usize);
                    self.pop_i32()
                }
                _ => {
                    self.i32c(0);
                    self.pop_i32()
                }
            }
        };
        self.inst(crate::ir::Inst::FuncTableIndex(tramp));
        let tidx = self.pop_i32();
        let ts = self.val_slice(&tas);
        let cs = self.val_slice(&caps);
        self.rt_out(
            RtImport::AllocClosure,
            &[
                A::W,
                A::P(Operand::Local(tidx)),
                A::P(Operand::Local(raw)),
                A::I64(Operand::I64(0)),
                A::P(ts),
                A::P(Operand::I32(len32(tas.len()))),
                A::P(cs),
                A::P(Operand::I32(len32(caps.len()))),
            ],
        )
    }

    fn make_bound_method(
        &mut self,
        func: MirFuncId,
        receiver: &MOp,
        frame: &BoundFrame,
    ) -> R<ValueLocal> {
        let reach = self.m.reach;
        let cfid_opt = reach.compiled_func_id(func);
        let target_has_type_args =
            cfid_opt.is_none_or(|cfid| reach.funcs[cfid.as_usize()].type_arity > 0);
        let Some(raw) = self.raw_func_ptr(func) else {
            return Err(self.unsupported(
                "Rvalue::MakeBoundMethod",
                format!("function FuncId({}) has no RawFunctionObject", func.raw()),
            ));
        };
        let recv = self.lower_operand(receiver)?;
        match frame {
            BoundFrame::Explicit(ts) if !ts.is_empty() => {
                let mut tas = Vec::new();
                for t in ts {
                    tas.push(self.eval_ty_template_val(t, "Rvalue::MakeBoundMethod")?);
                }
                let s = self.val_slice(&tas);
                self.rt_out(
                    RtImport::AllocBoundMethodTyped,
                    &[
                        A::W,
                        A::P(Operand::Local(raw)),
                        A::V(recv),
                        A::P(s),
                        A::P(Operand::I32(len32(tas.len()))),
                        A::I32(Operand::I32(0)),
                    ],
                )
            }
            BoundFrame::Receiver if target_has_type_args => self.rt_out(
                RtImport::AllocBoundMethodTyped,
                &[
                    A::W,
                    A::P(Operand::Local(raw)),
                    A::V(recv),
                    A::P(Operand::I32(0)),
                    A::P(Operand::I32(0)),
                    A::I32(Operand::I32(1)),
                ],
            ),
            _ => {
                if let Some(cfid) = cfid_opt
                    && let Some(&tramp) = self.m.trampolines.get(&cfid)
                {
                    self.inst(crate::ir::Inst::FuncTableIndex(tramp));
                    let tidx = self.pop_i32();
                    self.rt_out(
                        RtImport::AllocBoundMethod,
                        &[
                            A::W,
                            A::P(Operand::Local(tidx)),
                            A::P(Operand::Local(raw)),
                            A::I64(Operand::I64(0)),
                            A::V(recv),
                        ],
                    )
                } else {
                    self.rt_out(
                        RtImport::AllocBoundMethodTyped,
                        &[
                            A::W,
                            A::P(Operand::Local(raw)),
                            A::V(recv),
                            A::P(Operand::I32(0)),
                            A::P(Operand::I32(0)),
                            A::I32(Operand::I32(0)),
                        ],
                    )
                }
            }
        }
    }
}

pub(crate) fn len32(n: usize) -> i32 {
    i32::try_from(n).expect("length fits i32")
}
