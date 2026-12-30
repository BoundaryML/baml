//! Unit and integration tests for `baml_wasm` core passes:
//! - Relocatable `.o` linking with real `rust-lld -flavor wasm --gc-sections`
//! - Compile-time GC-root verifier
//! - Liveness-based local allocator compaction
//! - Interference-based spill-slot sharing & clean-in-slot dirty tracking
//! - Zero scalar reloads on normal call return paths
//! - Single-pass dynamic `.wasm` emission

use std::process::Command;

use baml_wasm::{
    Callee, DataReloc, Effects, EmitError, ExportedDataSym, Function, FunctionAbi, Inst,
    LocalClass, ModuleBases, ModuleBuilder, Operand, OverflowAction, ParamKind, ResultBox,
    ResumeDelivery, RuntimeConfig, SafepointCall, Terminator, WorkerLayout, validate_module,
};
use wasm_encoder::{Instruction, ValType};

fn test_layout() -> WorkerLayout {
    WorkerLayout {
        stack_limit: u32::try_from(bex2_abi::OS_WORKER_STACK_LIMIT_OFFSET).unwrap(),
        stack_floor: u32::try_from(bex2_abi::OS_WORKER_STACK_FLOOR_OFFSET).unwrap(),
        top_fp: u32::try_from(bex2_abi::OS_WORKER_TOP_FP_OFFSET).unwrap(),
        status: u32::try_from(bex2_abi::OS_WORKER_STATUS_OFFSET).unwrap(),
        resume_value: u32::try_from(bex2_abi::OS_WORKER_RESUME_VALUE_OFFSET).unwrap(),
    }
}

#[test]
fn gc_verifier_rejects_derived_pointer_across_safepoint() {
    let mut mb =
        ModuleBuilder::new_dynamic(RuntimeConfig::new(test_layout()), ModuleBases::default());
    let rt_fn = mb.import_function("env", "baml_rt_noop", &[], &[]);
    let ov_fn = mb.import_function("env", "baml_rt_overflow", &[], &[]);
    let fid = mb.declare_baml_function("bad_derived", &[], &[]);

    let mut f = Function::new("bad_derived", FunctionAbi::Baml, &[], &[]);
    f.set_overflow(OverflowAction::CallAndReturn(ov_fn));
    let derived = f.new_local(ValType::I32, LocalClass::Derived);
    let b0 = f.entry();
    let b1 = f.new_block();

    f.push(b0, Inst::i32_const(123));
    f.push(b0, Inst::local_set(derived));
    f.terminate(
        b0,
        Terminator::Safepoint(Box::new(SafepointCall {
            callee: Callee::Direct(rt_fn),
            args: vec![],
            results: vec![],
            effects: Effects {
                may_collect: true,
                may_throw: false,
                may_suspend: false,
            },
            resume: ResumeDelivery::None,
            next: b1,
            on_exception: None,
        })),
    );
    f.push(b1, Inst::local_get(derived));
    f.push(b1, Instruction::Drop.into());
    f.terminate(b1, Terminator::Return(vec![]));

    let err = mb
        .define_function(fid, &f)
        .expect_err("must reject derived ptr");
    assert!(
        matches!(err, EmitError::DerivedPointerAcrossSafepoint { .. }),
        "unexpected error: {err:?}"
    );
}

#[test]
fn local_allocator_compacts_200_sequential_temporaries() {
    let mut mb =
        ModuleBuilder::new_dynamic(RuntimeConfig::new(test_layout()), ModuleBases::default());
    let fid = mb.declare_baml_function("many_temps", &[], &[ValType::I64]);
    let mut f = Function::new("many_temps", FunctionAbi::Baml, &[], &[ValType::I64]);
    let b0 = f.entry();
    let mut prev = f.new_local(ValType::I64, LocalClass::Scalar);
    f.push(b0, Inst::i64_const(1));
    f.push(b0, Inst::local_set(prev));

    for _ in 0..200 {
        let next = f.new_local(ValType::I64, LocalClass::Scalar);
        f.push(b0, Inst::local_get(prev));
        f.push(b0, Inst::i64_const(1));
        f.push(b0, Instruction::I64Add.into());
        f.push(b0, Inst::local_set(next));
        prev = next;
    }
    f.terminate(b0, Terminator::Return(vec![Operand::Local(prev)]));

    mb.define_function(fid, &f).expect("define_function");
    let out = mb.finish_dynamic().expect("finish_dynamic");

    // Inspect the emitted wasm code section to verify local count is tiny (<= 6, not 201)!
    let mut local_count = 0u32;
    for payload in wasmparser::Parser::new(0).parse_all(&out.bytes) {
        if let Ok(wasmparser::Payload::CodeSectionEntry(body)) = payload {
            let reader = body.get_locals_reader().unwrap();
            for item in reader {
                let (cnt, _) = item.unwrap();
                local_count += cnt;
            }
        }
    }
    assert!(
        local_count <= 6,
        "expected <= 6 compacted locals for 200 sequential temps, got {local_count}"
    );
}

#[test]
fn spill_slot_sharing_and_clean_in_slot_tracking() {
    let mut cfg = RuntimeConfig::new(test_layout());
    cfg.engine_stack_charge = false;
    let mut mb = ModuleBuilder::new_dynamic(cfg, ModuleBases::default());
    let rt_gc = mb.import_function("env", "baml_rt_gc", &[], &[]);
    let ov_fn = mb.import_function("env", "baml_rt_ov", &[], &[]);
    let fid = mb.declare_baml_function("share_and_clean", &[], &[ValType::I64, ValType::I64]);

    let mut f = Function::new(
        "share_and_clean",
        FunctionAbi::Baml,
        &[],
        &[ValType::I64, ValType::I64],
    );
    f.set_overflow(OverflowAction::CallAndReturn(ov_fn));
    let v1 = f.new_value_local();
    let v2 = f.new_value_local();
    let b0 = f.entry();
    let b1 = f.new_block();
    let b2 = f.new_block();
    let b3 = f.new_block();

    // v1 live across safepoint 1, then dead; v2 live across safepoint 2 AND unmodified across
    // safepoint 3 -> v1 and v2 MUST share one 16B slot (32B frame), and safepoint 3 MUST elide
    // redundant spills of v2!
    f.push(b0, Inst::i64_const(1));
    f.push(b0, Inst::local_set(v1.header));
    f.push(b0, Inst::i64_const(2));
    f.push(b0, Inst::local_set(v1.payload));
    f.terminate(
        b0,
        Terminator::Safepoint(Box::new(SafepointCall {
            callee: Callee::Direct(rt_gc),
            args: vec![],
            results: vec![],
            effects: Effects {
                may_collect: true,
                may_throw: false,
                may_suspend: false,
            },
            resume: ResumeDelivery::None,
            next: b1,
            on_exception: None,
        })),
    );

    // Use v1 once to define v2, then v1 dies and v2 crosses safepoint 2.
    f.push(b1, Inst::local_get(v1.header));
    f.push(b1, Inst::local_set(v2.header));
    f.push(b1, Inst::local_get(v1.payload));
    f.push(b1, Inst::local_set(v2.payload));
    f.terminate(
        b1,
        Terminator::Safepoint(Box::new(SafepointCall {
            callee: Callee::Direct(rt_gc),
            args: vec![],
            results: vec![],
            effects: Effects {
                may_collect: true,
                may_throw: false,
                may_suspend: false,
            },
            resume: ResumeDelivery::None,
            next: b2,
            on_exception: None,
        })),
    );
    // Third safepoint with `v2` still live and unmodified: already clean in its slot!
    f.terminate(
        b2,
        Terminator::Safepoint(Box::new(SafepointCall {
            callee: Callee::Direct(rt_gc),
            args: vec![],
            results: vec![],
            effects: Effects {
                may_collect: true,
                may_throw: false,
                may_suspend: false,
            },
            resume: ResumeDelivery::None,
            next: b3,
            on_exception: None,
        })),
    );
    f.terminate(
        b3,
        Terminator::Return(vec![Operand::Local(v2.header), Operand::Local(v2.payload)]),
    );

    mb.define_function(fid, &f).expect("define");
    let out = mb.finish_dynamic().expect("finish_dynamic");
    assert_eq!(out.site_count, 3);

    // 1. Decode site table from the emitted Wasm data section and verify slot sharing:
    //    frame header (16B) + ONE shared Value slot (16B) = 32B across all 3 sites,
    //    all referencing the same Value slot offset.
    let site_table_addr = out.seg_addrs[out.site_table_seg.index() as usize];
    let mut site_bytes: Option<Vec<u8>> = None;
    let mut slot_store_count = 0usize;
    for payload in wasmparser::Parser::new(0).parse_all(&out.bytes) {
        match payload.expect("valid wasm") {
            wasmparser::Payload::DataSection(reader) => {
                for seg in reader {
                    let seg = seg.expect("data segment");
                    if let wasmparser::DataKind::Active { offset_expr, .. } = seg.kind {
                        let mut ops = offset_expr.get_operators_reader();
                        if let Ok(wasmparser::Operator::I32Const { value }) = ops.read()
                            && value.cast_unsigned() == site_table_addr
                        {
                            site_bytes = Some(seg.data.to_vec());
                        }
                    }
                }
            }
            wasmparser::Payload::CodeSectionEntry(body) => {
                let mut ops = body.get_operators_reader().expect("ops");
                while !ops.eof() {
                    if let wasmparser::Operator::I64Store { memarg } = ops.read().expect("op")
                        && (memarg.offset == 16 || memarg.offset == 24)
                    {
                        slot_store_count += 1;
                    }
                }
            }
            _ => {}
        }
    }
    let raw = site_bytes.expect("site table data segment must be present");
    assert_eq!(raw.len() % 4, 0);
    let words: Vec<u32> = raw
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_le_bytes)
        .collect();
    let table = bex2_heap_types::site_table::SiteTable::parse(&words).expect("valid site table");
    assert_eq!(table.site_count(), 3);
    let mut slot_offsets = Vec::new();
    for idx in 0..3 {
        let info = table.site(idx).expect("site");
        assert_eq!(
            info.frame_size, 32,
            "expected 32B frame (shared slot) at site {idx}"
        );
        let slots: Vec<_> = info.slots().collect();
        assert_eq!(slots.len(), 1, "expected 1 live Value slot at site {idx}");
        slot_offsets.push(slots[0].offset);
    }
    assert_eq!(
        slot_offsets,
        vec![16, 16, 16],
        "v1 and v2 must share the exact same Value slot offset 16"
    );
    // 2. Clean-slot store elision: v1 stored before site 0 (2 i64.stores), v2 stored before
    //    site 1 (2 i64.stores), and v2's spill before site 2 is elided (0 stores) -> total 4.
    assert_eq!(
        slot_store_count, 4,
        "expected exactly 4 i64.stores (v1 once + v2 once, elided on clean site 2), got {slot_store_count}"
    );
}

#[test]
fn relocatable_object_links_cleanly_with_real_rust_lld() {
    // Emit a realistic relocatable program.o exercising:
    // - external function import (`baml_rt_alloc_string` from libbex2_runtime.a)
    // - external data symbol (`BAML_WASM_WORKER` from libbex2_runtime.a)
    // - internal suspendable BAML function + resume thunk + site table (R_WASM_TABLE_INDEX_I32)
    // - exported data symbol (`BAML_PROGRAM`) with R_WASM_MEMORY_ADDR_I32 + R_WASM_TABLE_INDEX_I32
    // - exported entry function (`baml_test_entry`)
    let mut mb = ModuleBuilder::new_object(RuntimeConfig::for_object(test_layout()));
    let rt_alloc_str = mb.import_function(
        "env",
        "baml_rt_alloc_string",
        &[ValType::I32, ValType::I32, ValType::I32, ValType::I32],
        &[],
    );
    let rt_yield = mb.import_function("env", "baml_rt_yield", &[], &[]);

    let baml_fn = mb.declare_baml_function(
        "baml_demo",
        &[ParamKind::Scalar(ValType::I64)],
        &[ValType::I64],
    );
    let entry_fn = mb.declare_raw_function("baml_test_entry", &[], &[ValType::I64]);
    mb.export_function(entry_fn, "baml_test_entry");

    // Static literal string segment "hello"
    let lit_seg = mb.add_data_segment(".rodata.lit_hello", 1, b"hello".to_vec(), vec![], vec![]);

    // Define `baml_demo(fp, x: i64) -> i64`: calls `baml_rt_alloc_string` + `baml_rt_yield`, returns x + 1.
    {
        let mut f = Function::new(
            "baml_demo",
            FunctionAbi::Baml,
            &[ParamKind::Scalar(ValType::I64)],
            &[ValType::I64],
        );
        f.set_overflow(OverflowAction::CallAndReturn(rt_yield));
        f.set_result_box(ResultBox::ScalarWithHeader(1));
        let x = f.param(0)[0];
        let out_slot = f.reserve_scratch(16, 16).expect("reserve 16B out slot");
        let b0 = f.entry();
        let b1 = f.new_block();
        let b2 = f.new_block();

        f.terminate(
            b0,
            Terminator::Safepoint(Box::new(SafepointCall {
                callee: Callee::Direct(rt_alloc_str),
                args: vec![
                    Operand::Worker,
                    Operand::DataAddr {
                        segment: lit_seg,
                        offset: 0,
                    },
                    Operand::I32(5),
                    Operand::FrameAddr(out_slot),
                ],
                results: vec![],
                effects: Effects {
                    may_collect: true,
                    may_throw: false,
                    may_suspend: false,
                },
                resume: ResumeDelivery::None,
                next: b1,
                on_exception: None,
            })),
        );
        f.terminate(
            b1,
            Terminator::Safepoint(Box::new(SafepointCall {
                callee: Callee::Direct(rt_yield),
                args: vec![],
                results: vec![],
                effects: Effects {
                    may_collect: true,
                    may_throw: false,
                    may_suspend: true,
                },
                resume: ResumeDelivery::None,
                next: b2,
                on_exception: None,
            })),
        );
        f.push(b2, Inst::local_get(x));
        f.push(b2, Inst::i64_const(1));
        f.push(b2, Instruction::I64Add.into());
        f.push(b2, Inst::local_set(x));
        f.terminate(b2, Terminator::Return(vec![Operand::Local(x)]));
        mb.define_function(baml_fn, &f).expect("define baml_demo");
    }

    // Emit a mock `BAML_PROGRAM` segment containing pointers to the site table and `baml_demo`!
    let prog_seg = mb.add_data_segment(
        ".rodata.BAML_PROGRAM",
        8,
        vec![0u8; 16],
        vec![
            DataReloc::SiteTableAddr { at: 0 },
            DataReloc::FuncTableIndex {
                at: 8,
                func: baml_fn,
            },
        ],
        vec![ExportedDataSym {
            name: "BAML_PROGRAM".to_string(),
            offset: 0,
            size: 16,
            no_strip: true,
        }],
    );

    {
        let mut f = Function::new("baml_test_entry", FunctionAbi::Raw, &[], &[ValType::I64]);
        let b0 = f.entry();
        f.push(
            b0,
            Inst::DataAddr {
                segment: prog_seg,
                offset: 0,
            },
        );
        f.push(b0, Instruction::Drop.into());
        f.push(b0, Inst::i32_const(0));
        f.push(b0, Inst::i64_const(41));
        f.push(b0, Inst::Call(baml_fn));
        let res = f.new_local(ValType::I64, LocalClass::Scalar);
        f.push(b0, Inst::local_set(res));
        f.terminate(b0, Terminator::Return(vec![Operand::Local(res)]));
        mb.define_function(entry_fn, &f).expect("define entry");
    }

    let obj = mb.finish_object().expect("finish_object");
    let tmp = tempfile::tempdir().expect("tempdir");
    let obj_path = tmp.path().join("program.o");
    let out_wasm = tmp.path().join("linked.wasm");
    std::fs::write(&obj_path, &obj.bytes).expect("write program.o");

    // Locate `rust-lld` from the active rustc sysroot and `libbex2_runtime.a` if built.
    let sysroot_out = Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .expect("rustc --print sysroot");
    let sysroot = String::from_utf8(sysroot_out.stdout).unwrap();
    let sysroot = sysroot.trim();

    let mut lld_path = None;
    let lld_name = format!("rust-lld{}", std::env::consts::EXE_SUFFIX);
    let rustlib = std::path::Path::new(sysroot).join("lib/rustlib");
    if let Ok(entries) = std::fs::read_dir(&rustlib) {
        for e in entries.flatten() {
            let cand = e.path().join("bin").join(&lld_name);
            if cand.is_file() {
                lld_path = Some(cand);
                break;
            }
        }
    }
    let Some(lld) = lld_path else {
        panic!("{lld_name} not found in sysroot {sysroot}");
    };

    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir.join("../..");
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(|raw| {
            let p = std::path::PathBuf::from(raw);
            if p.is_absolute() {
                p
            } else {
                workspace_root.join(p)
            }
        })
        .unwrap_or_else(|| workspace_root.join("target"));
    let rt_archive = target_dir.join("wasm32-unknown-unknown/debug/libbex2_runtime.a");
    if !rt_archive.is_file() {
        let require_link = std::env::var("BAML_WASM_REQUIRE_LINK")
            .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        assert!(
            !require_link,
            "BAML_WASM_REQUIRE_LINK is set, but {} does not exist (run cargo build --target wasm32-unknown-unknown -p bex2_runtime)",
            rt_archive.display()
        );
        #[expect(clippy::print_stderr, reason = "test skip diagnostic")]
        {
            eprintln!(
                "skipping linker test: {} not built (run cargo build --target wasm32-unknown-unknown -p bex2_runtime)",
                rt_archive.display()
            );
        }
        return;
    }

    let status = Command::new(&lld)
        .args([
            "-flavor",
            "wasm",
            "--fatal-warnings",
            "--gc-sections",
            "--no-entry",
            "--export-table",
            "--growable-table",
            "--export=BAML_PROGRAM",
        ])
        .arg(&obj_path)
        .arg(&rt_archive)
        .arg("-o")
        .arg(&out_wasm)
        .output()
        .expect("invoke rust-lld");

    assert!(
        status.status.success(),
        "rust-lld failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&status.stdout),
        String::from_utf8_lossy(&status.stderr)
    );

    let linked_bytes = std::fs::read(&out_wasm).expect("read linked.wasm");
    validate_module(&linked_bytes).expect("linked wasm must pass wasmparser validation");
}

#[test]
fn backedge_fuel_poll_pointing_to_loop_header_stays_reducible() {
    let mut mb =
        ModuleBuilder::new_dynamic(RuntimeConfig::new(test_layout()), ModuleBases::default());
    let rt_yield = mb.import_function("env", "baml_rt_yield", &[], &[]);
    let ov_fn = mb.import_function("env", "baml_rt_ov", &[], &[]);
    let fid = mb.declare_baml_function(
        "sum_loop",
        &[ParamKind::Scalar(ValType::I64)],
        &[ValType::I64],
    );

    let mut f = mb.new_function(fid);
    f.set_overflow(OverflowAction::CallAndReturn(ov_fn));
    let n = f.param(0)[0];
    let i = f.new_local(ValType::I64, LocalClass::Scalar);
    let acc = f.new_local(ValType::I64, LocalClass::Scalar);
    let cond = f.new_local(ValType::I32, LocalClass::Scalar);
    let b0 = f.entry();
    let header = f.new_block();
    let body = f.new_block();
    let poll = f.new_block();
    let exit = f.new_block();

    // i = 0; acc = 0; goto header
    f.push(b0, Inst::i64_const(0));
    f.push(b0, Inst::local_set(i));
    f.push(b0, Inst::i64_const(0));
    f.push(b0, Inst::local_set(acc));
    f.terminate(b0, Terminator::Goto(header));

    // header: if i < n { body } else { exit }
    f.push(header, Inst::local_get(i));
    f.push(header, Inst::local_get(n));
    f.push(header, Instruction::I64LtS.into());
    f.push(header, Inst::local_set(cond));
    f.terminate(
        header,
        Terminator::Branch {
            cond,
            then_block: body,
            else_block: exit,
        },
    );

    // body: acc += i; i += 1; if (i & 63) == 0 { poll } else { header }
    f.push(body, Inst::local_get(acc));
    f.push(body, Inst::local_get(i));
    f.push(body, Instruction::I64Add.into());
    f.push(body, Inst::local_set(acc));
    f.push(body, Inst::local_get(i));
    f.push(body, Inst::i64_const(1));
    f.push(body, Instruction::I64Add.into());
    f.push(body, Inst::local_set(i));
    f.push(body, Inst::local_get(i));
    f.push(body, Inst::i64_const(63));
    f.push(body, Instruction::I64And.into());
    f.push(body, Instruction::I64Eqz.into());
    f.push(body, Inst::local_set(cond));
    f.terminate(
        body,
        Terminator::Branch {
            cond,
            then_block: poll,
            else_block: header,
        },
    );

    // poll: suspendable yield whose `next` is `header` directly!
    f.terminate(
        poll,
        Terminator::Safepoint(Box::new(SafepointCall {
            callee: Callee::Direct(rt_yield),
            args: vec![],
            results: vec![],
            effects: Effects {
                may_collect: true,
                may_throw: false,
                may_suspend: true,
            },
            resume: ResumeDelivery::None,
            next: header,
            on_exception: None,
        })),
    );

    f.terminate(exit, Terminator::Return(vec![Operand::Local(acc)]));

    mb.define_function(fid, &f).expect("define sum_loop");
    let out = mb.finish_dynamic().expect("finish_dynamic");

    // Verify `sum_loop` has 1 clean wasm loop and ZERO `br_table` inside the loop!
    let mut loops = 0usize;
    let mut br_tables_inside_loop = 0usize;
    for payload in wasmparser::Parser::new(0).parse_all(&out.bytes) {
        if let Ok(wasmparser::Payload::CodeSectionEntry(body)) = payload {
            let mut ops = body.get_operators_reader().unwrap();
            let mut func_loops = 0usize;
            let mut loop_depth = 0usize;
            let mut block_stack: Vec<bool> = Vec::new();
            let mut inside = 0usize;
            while !ops.eof() {
                match ops.read().unwrap() {
                    wasmparser::Operator::Loop { .. } => {
                        func_loops += 1;
                        loop_depth += 1;
                        block_stack.push(true);
                    }
                    wasmparser::Operator::Block { .. } | wasmparser::Operator::If { .. } => {
                        block_stack.push(false);
                    }
                    wasmparser::Operator::End => {
                        if block_stack.pop() == Some(true) {
                            loop_depth -= 1;
                        }
                    }
                    wasmparser::Operator::BrTable { .. } if loop_depth > 0 => {
                        inside += 1;
                    }
                    _ => {}
                }
            }
            if func_loops > 0 {
                loops = func_loops;
                br_tables_inside_loop = inside;
            }
        }
    }
    assert_eq!(loops, 1, "expected 1 clean wasm loop, got {loops}");
    assert_eq!(
        br_tables_inside_loop, 0,
        "reducible loop must have 0 br_tables inside the loop, got {br_tables_inside_loop}"
    );
}
