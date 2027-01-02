//! Rust-internal `MirBody<PreMir>` and Salsa IR invariant tests for `baml_compiler2_borrowck`.
//!
//! These tests inspect internal `PreMir` / `CheckedPreMir` / Salsa structures (`PreStmt`,
//! `PreTerm`, `LocalKind`, `ConstructKind`, `LendKind`, `DropIfOwned`, `PartialEq`/`Eq`)
//! or construct `MirBody<PreMir>` directly without going through BAML source syntax.

use std::path::Path;

use baml_base::{SourceFile, SourceRootKind};
use baml_bcu::mir::{
    AccessMode, BasicBlock, BlockId, CallHeapOp, Constant, FallibleHeapOp, InPlaceMutAllocHeapOp,
    InPlaceMutHeapOp, IndexKind, InlineHeapOp, Local, LocalDecl, LocalKind, MirBody, Place,
    PureHeapOp, RuntimeTy, Rvalue, Statement, StatementKind, Terminator,
};
use baml_compiler_diagnostics::{Diagnostic, DiagnosticId, Severity};
use baml_compiler2_borrowck::{
    BorrowCheckCtx, BorrowDiagnostic, CheckedPreMir, ConstructKind, ElemMeta, FieldMeta, LendKind,
    LendsClauseInfo, LendsPlaceInfo, PreLocalMeta, PreMir, PreOperand, PreStmt, PreTerm,
    check_and_close_borrows,
};
use baml_compiler2_hir::body::BodyOwnerId;
use baml_compiler2_mir::{check_body_borrows, check_body_pre_mir};
use baml_db::{ProjectDatabase, SourceRootSpec};

fn make_workspace_db() -> (ProjectDatabase, baml_base::SourceRoot) {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let root = db
        .add_source_root(SourceRootSpec::new(".", SourceRootKind::Workspace))
        .expect("fresh db has no workspace root");
    (db, root)
}

fn check_source(
    db: &mut ProjectDatabase,
    root: baml_base::SourceRoot,
    src: &str,
) -> (SourceFile, Vec<Diagnostic>) {
    let file = db
        .add_or_update_file_in(root, Path::new("main.baml"), src)
        .expect("update main.baml");
    let diags: Vec<Diagnostic> = db
        .check_file(file)
        .into_iter()
        .filter(|d| matches!(d.severity, Severity::Error))
        .collect();
    (file, diags)
}

fn pre_mir_fn(
    db: &ProjectDatabase,
    file: SourceFile,
    fn_name: &str,
) -> (CheckedPreMir, Vec<BorrowDiagnostic>) {
    let funcs = baml_compiler2_hir::item_data::file_functions(db, file);
    let loc = funcs
        .iter()
        .copied()
        .find(|&f| baml_compiler2_hir::item_data::function_data(db, f).name == fn_name)
        .unwrap_or_else(|| panic!("missing function `{fn_name}`"));
    check_body_pre_mir(db, BodyOwnerId::Function(loc)).expect("expected PreMir body")
}

// =============================================================================
// Salsa Early Cutoff: span-free `BorrowCheckSummary` + `CheckedPreMir` derive `PartialEq + Eq`
// =============================================================================

#[test]
fn checked_pre_mir_is_span_free_and_salsa_comparable() {
    let (mut db1, root1) = make_workspace_db();
    let (mut db2, root2) = make_workspace_db();

    let src_compact = r#"
function foo(own xs: int[], flag: bool) -> int throws never {
    borrow b = xs;
    if (flag) { own n = b.length(); n } else { xs.push(1); 0 }
}
"#;
    let src_reformatted = r#"
// Leading comment and extra whitespace for Salsa span-independence test!

function foo(
    own xs: int[],
    flag: bool
) -> int throws never {
    borrow b = xs;

    if (flag) {
        own n = b.length();
        n
    } else {
        xs.push(1);
        0
    }
}
"#;
    let (f1, d1) = check_source(&mut db1, root1, src_compact);
    let (f2, d2) = check_source(&mut db2, root2, src_reformatted);
    assert!(d1.is_empty(), "{d1:#?}");
    assert!(d2.is_empty(), "{d2:#?}");

    let loc1 = baml_compiler2_hir::item_data::file_functions(&db1, f1)[0];
    let loc2 = baml_compiler2_hir::item_data::file_functions(&db2, f2)[0];
    let s1 = check_body_borrows(&db1, BodyOwnerId::Function(loc1));
    let s2 = check_body_borrows(&db2, BodyOwnerId::Function(loc2));
    assert_eq!(
        s1, s2,
        "whitespace/comment-only edits must produce bit-for-bit identical BorrowCheckSummary"
    );

    let (c1, _) = pre_mir_fn(&db1, f1, "foo");
    let (c2, _) = pre_mir_fn(&db2, f2, "foo");
    assert_eq!(
        c1, c2,
        "whitespace/comment-only edits must produce bit-for-bit identical CheckedPreMir"
    );
}

// =============================================================================
// Direct `MirBody<PreMir>` inline MIR (`//baml:trust_me_bro`) ownership checking
// =============================================================================

struct InlineTestCtx {
    fn_lends: Option<LendsClauseInfo>,
    elem_is_copy: bool,
}

impl BorrowCheckCtx for InlineTestCtx {
    fn fn_name(&self) -> &'static str {
        "inline_mir_test"
    }
    fn fn_ret_is_copy(&self) -> bool {
        false
    }
    fn fn_lends(&self) -> Option<&LendsClauseInfo> {
        self.fn_lends.as_ref()
    }
    fn is_inline_mir(&self) -> bool {
        true
    }
    fn field_meta(&self, _place: &Place) -> FieldMeta {
        FieldMeta {
            name: baml_base::Name::new("_field"),
            is_mut: false,
            is_copy: false,
            may_drop: true,
            is_drop_class: false,
        }
    }
    fn elem_meta(&self, _place: &Place) -> ElemMeta {
        ElemMeta {
            is_copy: self.elem_is_copy,
            may_drop: !self.elem_is_copy,
        }
    }
}

fn mk_pre_local(
    ty: RuntimeTy,
    kind: LocalKind,
    is_param: bool,
    is_copy: bool,
) -> LocalDecl<PreMir> {
    let mut meta = PreLocalMeta::temp(kind, 0, is_copy, !is_copy);
    meta.is_param = is_param;
    meta.is_synthetic_temp = !is_param;
    LocalDecl {
        name: None,
        ty,
        is_captured: false,
        maybe_omitted: false,
        checked_unknown: false,
        meta,
    }
}

fn mk_pre_stmt(kind: StatementKind<PreMir>) -> Statement<PreMir> {
    Statement { kind, span: None }
}

fn mk_pre_body(locals: Vec<LocalDecl<PreMir>>, blocks: Vec<BasicBlock<PreMir>>) -> MirBody<PreMir> {
    MirBody {
        blocks,
        entry: BlockId(0),
        locals,
        captures: Vec::new(),
    }
}

#[test]
fn inline_mir_pre_mir_rejects_raw_non_copy_index_and_double_move() {
    // 1. Raw `copy _1[_2]` on non-Copy `T[]` -> rejected by Stage 2!
    let mut bb0 = BasicBlock::new(BlockId(0));
    bb0.statements.push(mk_pre_stmt(StatementKind::Assign {
        destination: Place::Local(Local(0)),
        value: Rvalue::Use(PreOperand::copy(Place::Index {
            base: Box::new(Place::Local(Local(1))),
            index: Local(2),
            kind: IndexKind::Array,
        })),
    }));
    bb0.terminator = Some(Terminator::Return);

    let body = mk_pre_body(
        vec![
            mk_pre_local(RuntimeTy::Unknown, LocalKind::Own, false, false),
            mk_pre_local(
                RuntimeTy::List(Box::new(RuntimeTy::Unknown)),
                LocalKind::Borrow,
                true,
                false,
            ),
            mk_pre_local(RuntimeTy::Int, LocalKind::Borrow, true, true),
        ],
        vec![bb0],
    );
    let ctx = InlineTestCtx {
        fn_lends: None,
        elem_is_copy: false,
    };
    let (_, diags) = check_and_close_borrows(body, &ctx);
    assert!(
        !diags.is_empty(),
        "raw `copy` of non-Copy index in PreMir must be REJECTED by Stage 2"
    );

    // 2. Double-move of an `Own` non-Copy parameter via `own _2` in `heap.array_push`.
    let mut dm_bb0 = BasicBlock::new(BlockId(0));
    dm_bb0.statements.push(mk_pre_stmt(StatementKind::Assign {
        destination: Place::Local(Local(3)),
        value: Rvalue::Heap {
            op: InlineHeapOp::InPlaceMutAlloc(InPlaceMutAllocHeapOp::ArrayPush),
            args: vec![
                PreOperand::borrow_mut(Place::Local(Local(1))),
                PreOperand::own(Place::Local(Local(2))),
            ],
        },
    }));
    dm_bb0.statements.push(mk_pre_stmt(StatementKind::Assign {
        destination: Place::Local(Local(4)),
        value: Rvalue::Heap {
            op: InlineHeapOp::InPlaceMutAlloc(InPlaceMutAllocHeapOp::ArrayPush),
            args: vec![
                PreOperand::borrow_mut(Place::Local(Local(1))),
                PreOperand::own(Place::Local(Local(2))),
            ],
        },
    }));
    dm_bb0.terminator = Some(Terminator::Return);

    let dm_body = mk_pre_body(
        vec![
            mk_pre_local(RuntimeTy::Null, LocalKind::Own, false, true),
            mk_pre_local(
                RuntimeTy::List(Box::new(RuntimeTy::Unknown)),
                LocalKind::BorrowMut,
                true,
                false,
            ),
            mk_pre_local(RuntimeTy::Unknown, LocalKind::Own, true, false),
            mk_pre_local(RuntimeTy::Null, LocalKind::Own, false, true),
            mk_pre_local(RuntimeTy::Null, LocalKind::Own, false, true),
        ],
        vec![dm_bb0],
    );
    let dm_ctx = InlineTestCtx {
        fn_lends: None,
        elem_is_copy: false,
    };
    let (_, dm_diags) = check_and_close_borrows(dm_body, &dm_ctx);
    assert!(
        dm_diags.iter().any(|d| d.id == DiagnosticId::UseAfterMove),
        "double consuming push of non-Copy Own param must emit UseAfterMove, got: {dm_diags:#?}"
    );
}

#[test]
fn inline_mir_pre_mir_accepts_valid_leaf_heap_ops() {
    // 1. `heap.array_pop` returning owned `T?`
    let mut pop_bb0 = BasicBlock::new(BlockId(0));
    pop_bb0.statements.push(mk_pre_stmt(StatementKind::Assign {
        destination: Place::Local(Local(0)),
        value: Rvalue::Heap {
            op: InlineHeapOp::InPlaceMut(InPlaceMutHeapOp::ArrayPop),
            args: vec![PreOperand::borrow_mut(Place::Local(Local(1)))],
        },
    }));
    pop_bb0.terminator = Some(Terminator::Return);
    let pop_body = mk_pre_body(
        vec![
            mk_pre_local(RuntimeTy::Unknown, LocalKind::Own, false, false),
            mk_pre_local(
                RuntimeTy::List(Box::new(RuntimeTy::Unknown)),
                LocalKind::BorrowMut,
                true,
                false,
            ),
        ],
        vec![pop_bb0],
    );
    let pop_ctx = InlineTestCtx {
        fn_lends: None,
        elem_is_copy: false,
    };
    let (_, pop_diags) = check_and_close_borrows(pop_body, &pop_ctx);
    assert!(pop_diags.is_empty(), "got {pop_diags:#?}");

    // 2. Multi-block `heap.array_at` with explicit `PreTerm::Lend` (`lends { self }`)
    let mut at_bb0 = BasicBlock::new(BlockId(0));
    at_bb0.terminator = Some(Terminator::Branch {
        condition: PreOperand::Constant(Constant::Bool(true)),
        then_block: BlockId(1),
        else_block: BlockId(2),
    });
    let mut at_bb1 = BasicBlock::new(BlockId(1));
    at_bb1.statements.push(mk_pre_stmt(StatementKind::Assign {
        destination: Place::Local(Local(3)),
        value: Rvalue::Heap {
            op: InlineHeapOp::Pure(PureHeapOp::ArrayAt),
            args: vec![
                PreOperand::borrow(Place::Local(Local(1))),
                PreOperand::copy(Place::Local(Local(2))),
            ],
        },
    }));
    at_bb1.statements.push(mk_pre_stmt(StatementKind::Assign {
        destination: Place::Local(Local(0)),
        value: Rvalue::Heap {
            op: InlineHeapOp::Pure(PureHeapOp::MarkBorrowed),
            args: vec![PreOperand::borrow(Place::Local(Local(3)))],
        },
    }));
    at_bb1.terminator = Some(Terminator::Phase(PreTerm::Lend {
        kind: LendKind::Borrow(Place::Local(Local(0))),
        value: PreOperand::borrow(Place::Local(Local(0))),
    }));
    let mut at_bb2 = BasicBlock::new(BlockId(2));
    at_bb2.statements.push(mk_pre_stmt(StatementKind::Assign {
        destination: Place::Local(Local(0)),
        value: Rvalue::Use(PreOperand::Constant(Constant::Null)),
    }));
    at_bb2.terminator = Some(Terminator::Phase(PreTerm::Lend {
        kind: LendKind::Borrow(Place::Local(Local(0))),
        value: PreOperand::borrow(Place::Local(Local(0))),
    }));

    let at_body = mk_pre_body(
        vec![
            mk_pre_local(RuntimeTy::Unknown, LocalKind::Own, false, false),
            mk_pre_local(
                RuntimeTy::List(Box::new(RuntimeTy::Unknown)),
                LocalKind::Borrow,
                true,
                false,
            ),
            mk_pre_local(RuntimeTy::Int, LocalKind::Borrow, true, true),
            mk_pre_local(RuntimeTy::Unknown, LocalKind::Borrow, false, false),
        ],
        vec![at_bb0, at_bb1, at_bb2],
    );
    let at_ctx = InlineTestCtx {
        fn_lends: Some(LendsClauseInfo {
            places: vec![LendsPlaceInfo {
                param_local: Local(1),
                fields: Vec::new(),
                is_mut: false,
            }],
            ret_mut: false,
        }),
        elem_is_copy: false,
    };
    let (_, at_diags) = check_and_close_borrows(at_body, &at_ctx);
    assert!(at_diags.is_empty(), "got {at_diags:#?}");

    // 3. `heap.map_set` returning owned evicted value
    let mut map_bb0 = BasicBlock::new(BlockId(0));
    map_bb0.terminator = Some(Terminator::HeapCall {
        op: CallHeapOp::Fallible(FallibleHeapOp::MapSet),
        type_args: Vec::new(),
        args: vec![
            PreOperand::borrow_mut(Place::Local(Local(1))),
            PreOperand::own(Place::Local(Local(2))),
            PreOperand::own(Place::Local(Local(3))),
        ],
        destination: Place::Local(Local(0)),
        target: BlockId(1),
        unwind: None,
    });
    let mut map_bb1 = BasicBlock::new(BlockId(1));
    map_bb1.terminator = Some(Terminator::Return);
    let map_body = mk_pre_body(
        vec![
            mk_pre_local(RuntimeTy::Unknown, LocalKind::Own, false, false),
            mk_pre_local(RuntimeTy::Unknown, LocalKind::BorrowMut, true, false),
            mk_pre_local(RuntimeTy::String, LocalKind::Own, true, false),
            mk_pre_local(RuntimeTy::Unknown, LocalKind::Own, true, false),
        ],
        vec![map_bb0, map_bb1],
    );
    let map_ctx = InlineTestCtx {
        fn_lends: None,
        elem_is_copy: false,
    };
    let (_, map_diags) = check_and_close_borrows(map_body, &map_ctx);
    assert!(map_diags.is_empty(), "got {map_diags:#?}");
}

// =============================================================================
// Internal `PreMir` LocalKind / PreStmt / PreTerm IR Invariants
// =============================================================================

#[test]
fn pre_mir_zero_indirection_classification() {
    let (mut db, root) = make_workspace_db();
    let src = r#"
class Item { mut name: string }
class Cart {
  mut items: Item[]
  function item(mut self, index: int) -> Item lends mut { mut self.items } {
    lend self.items[index]
  }
}
function plan_demo(own cart: Cart, own m: baml.sync.Mutex<int>) -> void {
  borrow look = cart.items;
  drop look;
  borrow mut direct = cart.items;
  drop direct;
  borrow mut lent_item = cart.item(0);
  drop lent_item;
  m.with((mut locked) -> {
    locked += 1;
  });
}
"#;
    let (file, diags) = check_source(&mut db, root, src);
    assert!(diags.is_empty(), "expected 0 diagnostics, got: {diags:?}");

    let (checked, borrow_diags) = pre_mir_fn(&db, file, "plan_demo");
    assert!(borrow_diags.is_empty(), "got {borrow_diags:?}");
    let find_local = |name: &str| {
        checked
            .body()
            .locals
            .iter()
            .find(|l| l.name.as_deref() == Some(name))
            .unwrap_or_else(|| panic!("missing local `{name}`"))
    };
    assert_eq!(find_local("look").meta.kind, LocalKind::Borrow);
    assert_eq!(find_local("direct").meta.kind, LocalKind::BorrowMut);
    assert!(!find_local("direct").meta.is_lends_temp);
    assert_eq!(find_local("lent_item").meta.kind, LocalKind::BorrowMut);
    // Only `lent_item` is initialized from a `lends mut` call (backed by a SlotRef temp).
    let lends_temp_count = checked
        .body()
        .locals
        .iter()
        .filter(|l| l.meta.is_lends_temp)
        .count();
    assert!(
        lends_temp_count >= 1,
        "expected lent_item's call to produce a lends temp"
    );
}

#[test]
fn pre_mir_exports_init_kinds_lend_kinds_unnamed_lends_and_reverse_nll_releases() {
    let (mut db, root) = make_workspace_db();
    let src = r#"
class Ticket {
    id: int,
    implements baml.Drop {
        function drop(last self) -> void throws never {}
    }
}

class Holder {
    ticket: Ticket,
    mut count: int,
    implements baml.Drop {
        function drop(last self) -> void throws never {
            print(self.ticket.id);
        }
    }
}

function print(a: unknown) -> void throws never {}

function get_or_make(existing: Holder, t: Ticket, fresh: bool) -> Holder lends { existing, t } throws never {
    if (fresh) {
        borrow h = Holder { ticket: t, count: 0 };
        lend h
    } else {
        lend existing
    }
}

function forward_lends(existing: Holder, t: Ticket, fresh: bool) -> Holder lends { existing, t } throws never {
    borrow f = get_or_make(existing, t, fresh);
    lend f
}

function test_plan(own t: Ticket, existing: Holder, flag: bool) -> void throws never {
    // 1. Chained borrows: `h` (Exclusive) -> `r` (Borrow); both die after `print(r);`
    //    in strict reverse dependency order `[r, h]`.
    borrow h = Holder { ticket: t, count: 0 };
    borrow r = h.ticket;
    print(r);

    // 2. Direct `lends` call bound to `hl` -> dies before dead `else` branch and after `then` use.
    borrow hl = get_or_make(existing, t, flag);
    if (flag) {
        print(hl.count);
    } else {
        print(t.id);
    }

    // 3. Unnamed `lends` calls (discarded stmt + projected field) -> both get `DropIfOwned`.
    get_or_make(existing, t, true);
    borrow c = get_or_make(existing, t, false).count;
    print(c);
}
"#;
    let (file, diags) = check_source(&mut db, root, src);
    assert!(diags.is_empty(), "expected zero errors, got:\n{diags:#?}");

    // 1. Check `get_or_make`: `lend h` is MoveExclusive, `lend existing` is Borrow.
    {
        let (checked, borrow_diags) = pre_mir_fn(&db, file, "get_or_make");
        assert!(borrow_diags.is_empty(), "{borrow_diags:#?}");
        let mut has_move_exclusive = false;
        let mut has_borrow_lend = false;
        for bb in &checked.body().blocks {
            if let Some(Terminator::Phase(PreTerm::Lend { kind, .. })) = &bb.terminator {
                match kind {
                    LendKind::MoveExclusive(_) => has_move_exclusive = true,
                    LendKind::Borrow(_) => has_borrow_lend = true,
                }
            }
        }
        assert!(has_move_exclusive, "expected MoveExclusive lend for `h`");
        assert!(has_borrow_lend, "expected Borrow lend for `existing`");
    }

    // 2. Check `forward_lends`: `f` is MoveExclusive / lends temp forwarded via `PreTerm::Lend`.
    {
        let (checked, borrow_diags) = pre_mir_fn(&db, file, "forward_lends");
        assert!(borrow_diags.is_empty(), "{borrow_diags:#?}");
        let has_move_exclusive = checked.body().blocks.iter().any(|bb| {
            matches!(
                bb.terminator,
                Some(Terminator::Phase(PreTerm::Lend {
                    kind: LendKind::MoveExclusive(_),
                    ..
                }))
            )
        });
        assert!(
            has_move_exclusive,
            "expected forwarded `lend f` to use MoveExclusive"
        );
    }

    // 3. Check `test_plan`: local kinds, reverse NLL close order (`r` before `h`), and DropIfOwned.
    {
        let (checked, borrow_diags) = pre_mir_fn(&db, file, "test_plan");
        assert!(borrow_diags.is_empty(), "{borrow_diags:#?}");
        let local_by_name = |name: &str| {
            checked
                .body()
                .locals
                .iter()
                .enumerate()
                .find(|(_, l)| l.name.as_deref() == Some(name))
                .map(|(i, l)| (Local(i), l))
                .unwrap_or_else(|| panic!("missing local `{name}`"))
        };
        let (h_local, h_decl) = local_by_name("h");
        let (r_local, r_decl) = local_by_name("r");
        let (hl_local, hl_decl) = local_by_name("hl");
        let (_c_local, c_decl) = local_by_name("c");
        assert_eq!(h_decl.meta.kind, LocalKind::Exclusive);
        assert_eq!(r_decl.meta.kind, LocalKind::Borrow);
        assert_eq!(c_decl.meta.kind, LocalKind::Borrow);
        assert!(
            hl_decl.meta.is_lends_temp || hl_decl.meta.kind == LocalKind::Exclusive,
            "expected `hl` to be Exclusive/lends_temp, got {:?}",
            hl_decl.meta
        );

        // Verify `r` closes before `h` (strict reverse dependency order).
        let mut saw_r_then_h = false;
        let mut hl_drop_if_owned_count = 0usize;
        let mut total_drop_if_owned = 0usize;
        for bb in &checked.body().blocks {
            let mut r_pos = None;
            let mut h_pos = None;
            for (idx, stmt) in bb.statements.iter().enumerate() {
                match &stmt.kind {
                    StatementKind::Phase(PreStmt::EndBorrow { local }) if *local == r_local => {
                        r_pos = Some(idx);
                    }
                    StatementKind::Phase(PreStmt::DropIfOwned { local }) => {
                        total_drop_if_owned += 1;
                        if *local == h_local {
                            h_pos = Some(idx);
                        }
                        if *local == hl_local {
                            hl_drop_if_owned_count += 1;
                        }
                    }
                    _ => {}
                }
            }
            if let (Some(rp), Some(hp)) = (r_pos, h_pos)
                && rp < hp
            {
                saw_r_then_h = true;
            }
        }
        assert!(
            saw_r_then_h,
            "expected `r` to close before `h` in strict reverse dependency order"
        );
        assert!(
            hl_drop_if_owned_count >= 2,
            "expected `hl` to be dropped on both `then` and dead `else` branches, got {hl_drop_if_owned_count}"
        );
        assert!(
            total_drop_if_owned >= 5,
            "expected DropIfOwned for h, hl (x2), and both unnamed lends calls, got {total_drop_if_owned}"
        );
    }
}

#[test]
fn pre_mir_dynamic_call_arg_borrow_classification() {
    let (mut db, root) = make_workspace_db();
    let src = r#"
class Zip {
    first: int[],
    second: int[],
}

class Box {
    val: int[],
}

function shorter(a: int[], b: int[]) -> int[] lends { a, b } throws never {
    if (a.length() <= b.length()) {
        lend a
    } else {
        lend b
    }
}

function test_dynamic_args(f: reflect.SharedFunction, own prices: int[], n: int) -> void {
    f(n);
    f(prices);
    f(shorter(prices, prices));
    f(Zip { first: prices, second: prices });
    f(Box { val: [1] });
    f(() -> { prices.length() });
    f(() -> { 42 });
}
"#;
    let (file, diags) = check_source(&mut db, root, src);
    assert!(diags.is_empty(), "expected zero errors, got:\n{diags:#?}");

    let (checked, borrow_diags) = pre_mir_fn(&db, file, "test_dynamic_args");
    assert!(borrow_diags.is_empty(), "got {borrow_diags:#?}");

    let mut modes = Vec::new();
    for bb in &checked.body().blocks {
        for stmt in &bb.statements {
            if let StatementKind::Phase(PreStmt::MarkDynamicArg { src, .. }) = &stmt.kind {
                modes.push(src.mode());
            }
        }
    }
    assert_eq!(
        modes.len(),
        7,
        "expected 7 MarkDynamicArg stmts, got {modes:?}"
    );
    let is_borrowed_flags: Vec<bool> = modes
        .iter()
        .map(|m| matches!(m, Some(AccessMode::Borrow | AccessMode::BorrowMut)))
        .collect();
    assert_eq!(
        is_borrowed_flags,
        vec![false, true, true, true, false, true, false],
        "unexpected MarkDynamicArg borrow classification: {modes:?}"
    );
}

#[test]
fn pre_mir_kept_lends_projection_paths_drop_if_owned() {
    let (mut db, root) = make_workspace_db();
    let src = r#"
class Inner {
    data: int[],
}

class Holder {
    data: int[],
    inner: Inner,
    implements baml.Drop {
        function drop(last self) -> void throws never {}
    }
}

class Pair {
    a: int[],
    b: int,
}

function print(a: unknown) -> void throws never {}

function make_holder(xs: int[]) -> Holder lends { xs } throws never {
    borrow h = Holder { data: xs, inner: Inner { data: xs } };
    lend h
}

function make_opt_holder(xs: int[], flag: bool) -> Holder? lends { xs } throws never {
    if (flag) {
        borrow h = Holder { data: xs, inner: Inner { data: xs } };
        lend h
    } else {
        lend null
    }
}

function make_list(xs: int[]) -> Holder[] lends { xs } throws never {
    borrow ls = [Holder { data: xs, inner: Inner { data: xs } }];
    lend ls
}

function make_pair(xs: int[]) -> Pair lends { xs } throws never {
    borrow p = Pair { a: xs, b: 1 };
    lend p
}

function test_kept_lends(own xs: int[], flag: bool) -> void throws never {
    borrow d1 = make_holder(xs).data;
    print(d1);

    borrow d2 = make_holder(xs).inner.data;
    print(d2);

    borrow d3 = make_list(xs)[0];
    print(d3);

    borrow d4 = (if (flag) { make_holder(xs) } else { make_holder(xs) }).data;
    print(d4);

    borrow d5 = if (flag) { make_holder(xs).data } else { make_holder(xs).data };
    print(d5);

    borrow d6 = make_opt_holder(xs, flag)?.data;
    print(d6);

    borrow (borrow d7, _) = (make_holder(xs).data, 1);
    print(d7);

    borrow Pair { a } = make_pair(xs);
    print(a);

    xs.push(42);
}
"#;
    let (file, diags) = check_source(&mut db, root, src);
    assert!(diags.is_empty(), "expected zero errors, got:\n{diags:#?}");

    let (checked, borrow_diags) = pre_mir_fn(&db, file, "test_kept_lends");
    assert!(borrow_diags.is_empty(), "got {borrow_diags:#?}");

    let lends_checks = checked
        .body()
        .blocks
        .iter()
        .flat_map(|bb| bb.statements.iter())
        .filter(|s| matches!(s.kind, StatementKind::Phase(PreStmt::LendsCheck { .. })))
        .count();
    let drop_if_owned = checked
        .body()
        .blocks
        .iter()
        .flat_map(|bb| bb.statements.iter())
        .filter(|s| matches!(s.kind, StatementKind::Phase(PreStmt::DropIfOwned { .. })))
        .count();
    assert!(
        lends_checks >= 9,
        "expected >= 9 LendsCheck statements across d1..d7 + make_pair, got {lends_checks}"
    );
    assert!(
        drop_if_owned >= 9,
        "expected close_borrows to emit DropIfOwned for all kept lends temps, got {drop_if_owned}"
    );
}

#[test]
fn pre_mir_branching_views_construct_exclusive() {
    let (mut db, root) = make_workspace_db();
    let src = r#"
class Ticket {
    mut id: int,
    implements baml.Drop {
        function drop(last self) -> void throws never {}
    }
}

class Holder {
    ticket: Ticket,
    count: int,
    implements baml.Drop {
        function drop(last self) -> void throws never {}
    }
}

function print(a: unknown) -> void throws never {}

function test_branching_views(
    own t: Ticket,
    opt: Holder?,
    existing: Holder,
    cond: bool,
    k: int
) -> void throws never {
    borrow h1 = opt ?? Holder { ticket: t, count: 1 };
    print(h1.count);

    borrow h2 = if (cond) { Holder { ticket: t, count: 1 } } else { existing };
    print(h2.count);

    borrow h3 = match (k) {
        0 => Holder { ticket: t, count: 1 },
        _ => existing,
    };
    print(h3.count);

    t.id = 99;
}
"#;
    let (file, diags) = check_source(&mut db, root, src);
    assert!(diags.is_empty(), "expected zero errors, got:\n{diags:#?}");

    let (checked, borrow_diags) = pre_mir_fn(&db, file, "test_branching_views");
    assert!(borrow_diags.is_empty(), "got {borrow_diags:#?}");

    for name in ["h1", "h2", "h3"] {
        let local = checked
            .body()
            .locals
            .iter()
            .find(|l| l.name.as_deref() == Some(name))
            .unwrap_or_else(|| panic!("missing `{name}`"));
        assert_eq!(
            local.meta.kind,
            LocalKind::Exclusive,
            "expected `{name}` to be LocalKind::Exclusive"
        );
    }
    let exclusive_constructs = checked
        .body()
        .blocks
        .iter()
        .flat_map(|bb| bb.statements.iter())
        .filter(|s| {
            matches!(
                s.kind,
                StatementKind::Phase(PreStmt::Construct {
                    kind: ConstructKind::Exclusive,
                    ..
                })
            )
        })
        .count();
    assert_eq!(
        exclusive_constructs, 3,
        "expected 3 Construct(Exclusive) for the 3 branching view literals"
    );
}

#[test]
fn pre_mir_structural_view_elems_and_short_circuit_drop_if_owned() {
    let (mut db, root) = make_workspace_db();
    let src = r#"
class Ticket {
    mut id: int,
    implements baml.Drop {
        function drop(last self) -> void throws never {}
    }
}

class Holder {
    ticket: Ticket,
    count: int,
    implements baml.Drop {
        function drop(last self) -> void throws never {}
    }
}

class Pair {
    a: Ticket,
    b: int[],
}

function print(a: unknown) -> void throws never {}

function test_8a_structural(own x: int[]) -> void throws never {
    borrow (borrow a, borrow b) = (Ticket { id: 1 }, x);
    print(a.id);
    print(b);
    x.push(1);

    borrow Pair { a: borrow pa, b: borrow pb } = Pair { a: Ticket { id: 2 }, b: x };
    print(pa.id);
    print(pb);
    x.push(2);
}

function test_8b_view_elems(own t1: Ticket, opt: Ticket?) -> void throws never {
    borrow h1 = Holder { ticket: (t1), count: 0 };
    print(h1.count);

    borrow h2 = Holder { ticket: { t1 }, count: 0 };
    print(h2.count);

    borrow h3 = Holder { ticket: opt ?? t1, count: 0 };
    print(h3.count);

    borrow h4 = Holder { ticket: opt ?? Ticket { id: 2 }, count: 0 };
    print(h4.count);

    borrow h5 = Holder { ticket: Ticket { id: 1 }, count: 0 };
    print(h5.count);

    t1.id = 77;
}

function test_8c_short_circuit(own t: Ticket, cond: bool, opt_int: int?) -> void throws never {
    borrow h1 = Holder { ticket: t, count: 0 };
    own ok1 = cond && { print(h1.count); true };
    t.id = 1;
    print(ok1);

    borrow h2 = Holder { ticket: t, count: 0 };
    own ok2 = cond || { print(h2.count); false };
    t.id = 2;
    print(ok2);

    borrow h3 = Holder { ticket: t, count: 0 };
    own v3 = opt_int ?? h3.count;
    t.id = 3;
    print(v3);
}
"#;
    let (file, diags) = check_source(&mut db, root, src);
    assert!(diags.is_empty(), "expected zero errors, got:\n{diags:#?}");

    // 8a: structural borrow views emit Construct(Exclusive)
    {
        let (checked, borrow_diags) = pre_mir_fn(&db, file, "test_8a_structural");
        assert!(borrow_diags.is_empty(), "{borrow_diags:#?}");
        let exclusive_constructs = checked
            .body()
            .blocks
            .iter()
            .flat_map(|bb| bb.statements.iter())
            .filter(|s| {
                matches!(
                    s.kind,
                    StatementKind::Phase(PreStmt::Construct {
                        kind: ConstructKind::Exclusive,
                        ..
                    })
                )
            })
            .count();
        assert!(
            exclusive_constructs >= 2,
            "expected >= 2 Construct(Exclusive) for both structural views, got {exclusive_constructs}"
        );
    }

    // 8b: view elems emit Construct(Exclusive)
    {
        let (checked, borrow_diags) = pre_mir_fn(&db, file, "test_8b_view_elems");
        assert!(borrow_diags.is_empty(), "{borrow_diags:#?}");
        let exclusive_constructs = checked
            .body()
            .blocks
            .iter()
            .flat_map(|bb| bb.statements.iter())
            .filter(|s| {
                matches!(
                    s.kind,
                    StatementKind::Phase(PreStmt::Construct {
                        kind: ConstructKind::Exclusive,
                        ..
                    })
                )
            })
            .count();
        assert!(
            exclusive_constructs >= 5,
            "expected >= 5 Construct(Exclusive) for h1..h5, got {exclusive_constructs}"
        );
    }

    // 8c: short-circuit branches emit DropIfOwned on both evaluated and skipped paths
    {
        let (checked, borrow_diags) = pre_mir_fn(&db, file, "test_8c_short_circuit");
        assert!(borrow_diags.is_empty(), "{borrow_diags:#?}");
        let drop_if_owned = checked
            .body()
            .blocks
            .iter()
            .flat_map(|bb| bb.statements.iter())
            .filter(|s| matches!(s.kind, StatementKind::Phase(PreStmt::DropIfOwned { .. })))
            .count();
        assert!(
            drop_if_owned >= 6,
            "expected DropIfOwned on both evaluated and short-circuit-skipped branches for h1, h2, h3, got {drop_if_owned}"
        );
    }
}

#[test]
fn pre_mir_lend_emits_defer_and_scope_exit_before_drop_local() {
    let (mut db, root) = make_workspace_db();
    let src = r#"
class Ticket {
    id: int,
    implements baml.Drop {
        function drop(last self) -> void throws never {}
    }
}

function use_ticket(t: Ticket) -> void throws never {}

function good_lend_with_defer_and_scope(arr: Ticket[]) -> Ticket lends { arr } throws never {
    own t = Ticket { id: 1 };
    defer { use_ticket(t); };
    scope {
        spawn { use_ticket(t); };
        lend arr[0];
    };
    lend arr[0]
}
"#;
    let (file, diags) = check_source(&mut db, root, src);
    assert!(diags.is_empty(), "expected zero errors, got:\n{diags:#?}");

    let (checked, borrow_diags) = pre_mir_fn(&db, file, "good_lend_with_defer_and_scope");
    assert!(borrow_diags.is_empty(), "got {borrow_diags:#?}");

    let saw_ordered_lend = checked.body().blocks.iter().any(|bb| {
        let mut last_cleanup = None;
        let mut first_drop = None;
        for (idx, stmt) in bb.statements.iter().enumerate() {
            match stmt.kind {
                StatementKind::Phase(PreStmt::DeferExit { .. } | PreStmt::ScopeExit { .. }) => {
                    last_cleanup = Some(idx);
                }
                StatementKind::Phase(PreStmt::DropLocal { .. }) => {
                    first_drop.get_or_insert(idx);
                }
                _ => {}
            }
        }
        matches!((last_cleanup, first_drop), (Some(c), Some(d)) if c < d)
    });
    assert!(
        saw_ordered_lend,
        "expected DeferExit/ScopeExit strictly BEFORE DropLocal on lend block"
    );
}
