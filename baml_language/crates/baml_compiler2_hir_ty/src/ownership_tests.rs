//! Comprehensive unit tests for single-owner mutability, move/borrow checking
//! (`E0198`–`E0203`), and `ReadOnly<T>` type rules.

use baml_compiler2_hir::body::BodyOwnerId;

use crate::{diagnostics::TirTypeError, infer::infer_body};

fn infer_fn_errors(source: &str, fn_name: &str) -> Vec<TirTypeError> {
    let (db, root) = crate::test_heads::make_test_db(source);
    let func = crate::lower::test_find_function(&db, root, fn_name);
    let result = infer_body(&db, BodyOwnerId::Function(func));
    result.diagnostics.iter().map(|d| d.error.clone()).collect()
}

#[test]
fn move_invalidates_source_local() {
    let src = r#"
class Order { id: int }
function take(move o: Order) -> int { o.id }
function bad() -> int {
    let a = Order { id: 1 };
    let b = a;
    a.id + b.id
}
function bad_call() -> int {
    let a = Order { id: 1 };
    let n = take(move a);
    n + a.id
}
"#;
    let e1 = infer_fn_errors(src, "bad");
    assert!(
        e1.iter()
            .any(|e| matches!(e, TirTypeError::UseOfMovedValue { name, .. } if name == "a")),
        "expected UseAfterMove for `a`, got {e1:?}"
    );
    let e2 = infer_fn_errors(src, "bad_call");
    assert!(
        e2.iter()
            .any(|e| matches!(e, TirTypeError::UseOfMovedValue { name, .. } if name == "a")),
        "expected UseAfterMove for `a`, got {e2:?}"
    );
}

#[test]
fn partial_field_move_and_restoration() {
    let src = r#"
class Item { name: string }
class Pair { left: Item, right: Item }

function ok_disjoint_and_restore() -> Pair {
    let p = Pair { left: Item { name: "a" }, right: Item { name: "b" } };
    let l = p.left;
    let _r_name = p.right.name;
    p.left = l;
    p
}

function bad_use_moved_field() -> string {
    let p = Pair { left: Item { name: "a" }, right: Item { name: "b" } };
    let l = p.left;
    p.left.name + l.name
}

function bad_use_partially_moved_whole() -> Pair {
    let p = Pair { left: Item { name: "a" }, right: Item { name: "b" } };
    let _l = p.left;
    p
}
"#;
    assert_eq!(infer_fn_errors(src, "ok_disjoint_and_restore"), vec![]);
    let e1 = infer_fn_errors(src, "bad_use_moved_field");
    assert!(
        e1.iter()
            .any(|e| matches!(e, TirTypeError::UseOfMovedValue { .. })),
        "expected UseAfterMove on moved field, got {e1:?}"
    );
    let e2 = infer_fn_errors(src, "bad_use_partially_moved_whole");
    assert!(
        e2.iter()
            .any(|e| matches!(e, TirTypeError::UseOfMovedValue { .. })),
        "expected UseAfterMove on partially moved whole struct, got {e2:?}"
    );
}

#[test]
fn branch_merge_and_diverging_branch_moves() {
    let src = r#"
class Order { id: int }
function take(move o: Order) -> int { o.id }

function bad_moved_in_one_branch(flag: bool) -> int {
    let o = Order { id: 1 };
    if (flag) {
        let _ = take(move o);
    }
    o.id
}

function ok_moved_in_diverging_branch(flag: bool) -> int {
    let o = Order { id: 1 };
    if (flag) {
        return take(move o);
    }
    o.id
}
"#;
    let e = infer_fn_errors(src, "bad_moved_in_one_branch");
    assert!(
        e.iter()
            .any(|d| matches!(d, TirTypeError::UseOfMovedValue { name, .. } if name == "o")),
        "expected UseAfterMove after branch merge, got {e:?}"
    );
    assert_eq!(infer_fn_errors(src, "ok_moved_in_diverging_branch"), vec![]);
}

#[test]
fn loop_move_detection_and_reinit() {
    let src = r#"
class Order { id: int }
function take(move o: Order) -> int { o.id }

function bad_move_in_loop() -> int {
    let o = Order { id: 1 };
    let sum = 0;
    let i = 0;
    while (i < 3) {
        sum += take(move o);
        i += 1;
    }
    sum
}

function ok_reinit_in_loop(flag: bool) -> int {
    let o = Order { id: 1 };
    let last = 0;
    while (flag) {
        last = take(move o);
        o = Order { id: last };
    }
    o.id
}
"#;
    let e = infer_fn_errors(src, "bad_move_in_loop");
    assert!(
        e.iter()
            .any(|d| matches!(d, TirTypeError::UseOfMovedValue { name, .. } if name == "o")),
        "expected UseAfterMove in loop, got {e:?}"
    );
    assert_eq!(infer_fn_errors(src, "ok_reinit_in_loop"), vec![]);
}

#[test]
fn read_only_param_and_self_mutation_rejected() {
    let src = r#"
class Counter {
    n: int,
    function bad_inc(self) -> void {
        self.n += 1;
    }
    function ok_inc(mut self) -> void {
        self.n += 1;
    }
}

function bad_mutate_param(c: Counter) -> void {
    c.n += 1;
}

function bad_call_mut_method_on_read_param(c: Counter) -> void {
    c.ok_inc();
}

function ok_mutate_mut_param(mut c: Counter) -> void {
    c.n = 2;
    c.ok_inc();
}
"#;
    let e1 = infer_fn_errors(src, "bad_mutate_param");
    assert!(
        e1.iter()
            .any(|d| matches!(d, TirTypeError::CannotMutateReadOnly { .. })),
        "expected CannotMutateReadOnly, got {e1:?}"
    );
    let e2 = infer_fn_errors(src, "bad_call_mut_method_on_read_param");
    assert!(
        e2.iter()
            .any(|d| matches!(d, TirTypeError::CannotMutateReadOnly { .. })),
        "expected CannotMutateReadOnly, got {e2:?}"
    );
    assert_eq!(infer_fn_errors(src, "ok_mutate_mut_param"), vec![]);
}

#[test]
fn cannot_move_out_of_borrow_or_index() {
    let src = r#"
class Item { name: string }

function bad_move_param(x: Item) -> Item {
    x
}

function bad_move_index(xs: Item[]) -> Item {
    let first = xs[0];
    first
}

function ok_copy_int_index(xs: int[]) -> int {
    let first = xs[0];
    first
}
"#;
    let e1 = infer_fn_errors(src, "bad_move_param");
    assert!(
        e1.iter()
            .any(|d| matches!(d, TirTypeError::CannotMoveOutOfBorrow { .. })),
        "expected CannotMoveOutOfBorrow, got {e1:?}"
    );
    let e2 = infer_fn_errors(src, "bad_move_index");
    assert!(
        e2.iter()
            .any(|d| matches!(d, TirTypeError::CannotMoveOutOfBorrow { .. })),
        "expected CannotMoveOutOfBorrow for array index, got {e2:?}"
    );
    assert_eq!(infer_fn_errors(src, "ok_copy_int_index"), vec![]);
}

#[test]
fn call_site_mut_and_move_modifier_enforcement() {
    let src = r#"
class Order { id: int }
function bump(mut o: Order) -> void { o.id += 1; }
function consume(move o: Order) -> int { o.id }
function read_only(o: Order) -> int { o.id }
function take_int(move n: int) -> int { n }

function ok_calls() -> int {
    let a = Order { id: 1 };
    bump(mut a);
    let _r = read_only(a);
    let _c1 = consume(move a);
    let _c2 = consume(Order { id: 2 }); // fresh rvalue: bare allowed
    let n = 5;
    take_int(n) // copyable int: bare allowed
}

function bad_missing_mut() -> void {
    let a = Order { id: 1 };
    bump(a);
}

function bad_missing_move() -> int {
    let a = Order { id: 1 };
    consume(a)
}

function bad_unexpected_mut() -> int {
    let a = Order { id: 1 };
    read_only(mut a)
}

function bad_unexpected_move() -> int {
    let a = Order { id: 1 };
    read_only(move a)
}
"#;
    assert_eq!(infer_fn_errors(src, "ok_calls"), vec![]);
    for name in [
        "bad_missing_mut",
        "bad_missing_move",
        "bad_unexpected_mut",
        "bad_unexpected_move",
    ] {
        let errs = infer_fn_errors(src, name);
        assert!(
            errs.iter()
                .any(|d| matches!(d, TirTypeError::PassModeMismatch { .. })),
            "{name}: expected CallSiteModifierMismatch, got {errs:?}"
        );
    }
}

#[test]
fn same_call_aliasing_exclusivity_and_disjoint_fields() {
    let src = r#"
class Item { v: int }
class Pair { a: Item, b: Item }
function swap_vals(mut x: Item, mut y: Item) -> void {
    let t = x.v;
    x.v = y.v;
    y.v = t;
}
function add_from(mut x: Item, y: Item) -> void {
    x.v += y.v;
}
function pair_and_item(mut p: Pair, mut x: Item) -> void {
    p.a.v += x.v;
}

function ok_disjoint_fields() -> int {
    let p = Pair { a: Item { v: 1 }, b: Item { v: 2 } };
    swap_vals(mut p.a, mut p.b);
    p.a.v
}

function bad_two_mut_same_var() -> void {
    let x = Item { v: 1 };
    swap_vals(mut x, mut x);
}

function bad_mut_and_read_same_var() -> void {
    let x = Item { v: 1 };
    add_from(mut x, x);
}

function bad_overlapping_parent_and_field() -> void {
    let p = Pair { a: Item { v: 1 }, b: Item { v: 2 } };
    pair_and_item(mut p, mut p.a);
}

function bad_two_array_indices(mut xs: Item[], i: int, j: int) -> void {
    swap_vals(mut xs[i], mut xs[j]);
}
"#;
    assert_eq!(infer_fn_errors(src, "ok_disjoint_fields"), vec![]);
    for name in [
        "bad_two_mut_same_var",
        "bad_mut_and_read_same_var",
        "bad_overlapping_parent_and_field",
        "bad_two_array_indices",
    ] {
        let errs = infer_fn_errors(src, name);
        assert!(
            errs.iter()
                .any(|d| matches!(d, TirTypeError::AliasingConflict { .. })),
            "{name}: expected AliasingViolation, got {errs:?}"
        );
    }
}

#[test]
fn readonly_deep_projection_covariance_and_anti_laundering() {
    let src = r#"
class Dog { name: string }
class Cat { name: string }
class Kennel {
    dogs: Dog[],
    function count(self) -> int { self.dogs.length() }
    function ro_count(self: ReadOnly<Self>) -> int { self.dogs.length() }
    function add(mut self, move d: Dog) -> void {
        let _ = d;
    }
}

interface Named {
    function label(self) -> string
}
interface MutableNamed {
    function rename(mut self, s: string) -> void
}
implement Named for Dog {
    function label(self) -> string { self.name }
}
implement MutableNamed for Dog {
    function rename(mut self, s: string) -> void { self.name = s; }
}

function accept_pets(pets: ReadOnly<(Dog | Cat)[]>) -> ReadOnly<Dog | Cat> {
    pets[0]
}
function accept_named(n: ReadOnly<Named>) -> string {
    n.label()
}

function ok_readonly_features(k: ReadOnly<Kennel>, d: ReadOnly<Dog>) -> string {
    let dogs = k.dogs;
    let first = dogs[0];
    let _c1 = k.count();
    let _c2 = k.ro_count();
    let _p = accept_pets(dogs);
    let _s = accept_named(d);
    let _ro_unk: ReadOnly<unknown> = d;
    // ReadOnly<T> is copyable: can be moved/reused multiple times.
    let copy1 = first;
    let copy2 = first;
    let _n1 = copy1.name;
    copy2.name
}

function bad_mutate_through_readonly_projection(k: ReadOnly<Kennel>) -> void {
    k.dogs[0].name = "oops";
}

function bad_call_mut_method_on_readonly(k: ReadOnly<Kennel>) -> void {
    k.add(Dog { name: "rex" });
}

function bad_launder_readonly_to_unknown(d: ReadOnly<Dog>) -> unknown {
    d
}

function bad_readonly_narrow_still_readonly(pet: ReadOnly<Dog | Cat>) -> void {
    if (pet is Dog) {
        pet.name = "mutated";
    }
}

function bad_readonly_mutable_interface(d: ReadOnly<Dog>) -> MutableNamed {
    d
}
"#;
    assert_eq!(infer_fn_errors(src, "ok_readonly_features"), vec![]);
    let e1 = infer_fn_errors(src, "bad_mutate_through_readonly_projection");
    assert!(
        e1.iter()
            .any(|d| matches!(d, TirTypeError::CannotMutateReadOnly { .. })),
        "expected CannotMutateReadOnly on deep ReadOnly projection, got {e1:?}"
    );
    let e2 = infer_fn_errors(src, "bad_call_mut_method_on_readonly");
    assert!(
        e2.iter()
            .any(|d| matches!(d, TirTypeError::CannotMutateReadOnly { .. })),
        "expected CannotMutateReadOnly on mut self method, got {e2:?}"
    );
    let e3 = infer_fn_errors(src, "bad_launder_readonly_to_unknown");
    assert!(
        !e3.is_empty(),
        "expected ReadOnly<Dog> -> unknown to be rejected, got no errors"
    );
    let e4 = infer_fn_errors(src, "bad_readonly_narrow_still_readonly");
    assert!(
        e4.iter()
            .any(|d| matches!(d, TirTypeError::CannotMutateReadOnly { .. })),
        "expected CannotMutateReadOnly after `is` narrowing on ReadOnly union, got {e4:?}"
    );
    let e5 = infer_fn_errors(src, "bad_readonly_mutable_interface");
    assert!(
        !e5.is_empty(),
        "expected ReadOnly<Dog> not to satisfy MutableNamed, got no errors"
    );
}
