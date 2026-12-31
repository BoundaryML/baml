//! Coherence tests (I7): `package_coherence_diagnostics` over each source,
//! with the expected set of `(definite, indeterminate)` violations pinned
//! per case, and the orphan rule's E0139 outcomes from
//! `validate_impl_signatures`.

use baml_db::ProjectDatabase;

use crate::engine::TestDbExt;

fn user_package(db: &ProjectDatabase, file: baml_base::SourceFile) -> baml_base::SourceRoot {
    baml_compiler2_hir::file_package::file_package(db, file).root
}

/// Assert the coherence check over `source` reports the expected
/// (definite, indeterminate) violation counts.
#[track_caller]
fn check_coherence(source: &str, definite: usize, indeterminate: usize) {
    let mut db = crate::compiler2_tir::support::make_db();
    let file = db.file("test.baml", source);
    let pkg = user_package(&db, file);
    let violations = baml_compiler2_hir_ty::interfaces::package_coherence_diagnostics(&db, pkg);
    let got_definite = violations.iter().filter(|v| !v.indeterminate).count();
    let got_indeterminate = violations.iter().filter(|v| v.indeterminate).count();
    assert_eq!(
        (got_definite, got_indeterminate),
        (definite, indeterminate),
        "violation counts (definite, indeterminate) mismatch: {violations:?}"
    );
}

/// Orphan outcomes: `(uncovered_param?)` per E0139 violation, source order.
#[track_caller]
fn check_orphans(source: &str, expected: &[Option<&str>]) {
    let mut db = crate::compiler2_tir::support::make_db();
    let file = db.file("test.baml", source);
    let pkg = user_package(&db, file);
    let got: Vec<Option<String>> = baml_compiler2_hir_ty::impls::source_impl_locs(&db, pkg)
        .iter()
        .flat_map(|&loc| baml_compiler2_hir_ty::interfaces::validate_impl_signatures(&db, loc))
        .filter_map(|(error, _)| match error {
            baml_compiler2_hir_ty::diagnostics::TirTypeError::ImplViolatesOrphanRule {
                uncovered_param,
                ..
            } => Some(
                uncovered_param
                    .as_ref()
                    .map(|name| name.as_str().to_string()),
            ),
            _ => None,
        })
        .collect();
    let expected: Vec<Option<String>> = expected
        .iter()
        .map(|param| param.map(str::to_string))
        .collect();
    assert_eq!(got, expected, "orphan outcomes mismatch");
}

/// `Label` is implemented for every concrete type, so the generic block below
/// also covers a box of a tuple or of a function.
#[test]
fn bound_met_by_a_blanket_impl_overlaps_a_tuple_or_function_instance() {
    for arg in ["int", "(int, int)", "(int) -> int throws never"] {
        check_coherence(
            &format!(
                r#"
interface Label {{ function label(self) -> string throws never; }}
implements<T> Label for T {{ function label(self) -> string throws never {{ "" }} }}
class Box<T> {{ item: T }}
interface Pick {{ function pick(self) -> string throws never; }}
implements<T extends Label> Pick for Box<T> {{ function pick(self) -> string throws never {{ "" }} }}
implements Pick for Box<{arg}> {{ function pick(self) -> string throws never {{ "" }} }}
"#
            ),
            1,
            0,
        );
    }
}

#[test]
fn duplicate_in_body_impls_overlap() {
    // A duplicate block is a degenerate overlap (rustc's
    // conflicting-implementations error for exact duplicates).
    check_coherence(
        r#"
interface Marker {}

class C {
    x: int
    implements Marker {}
    implements Marker {}
}
"#,
        1,
        0,
    );
}

#[test]
fn complementary_blankets_share_common_instance() {
    // `Pair<T, int>` vs `Pair<string, U>`: common instance
    // `Pair<string, int>` - found only by SYMMETRIC unification (either
    // side may bind), the case a one-directional matcher misses.
    check_coherence(
        r#"
interface Marker {}

class Pair<A, B> {
    a: A
    b: B
}

implement<T> Marker for Pair<T, int> {}
implement<U> Marker for Pair<string, U> {}
"#,
        1,
        0,
    );
}

#[test]
fn distinct_subjects_are_disjoint() {
    check_coherence(
        r#"
interface Marker {}

implement Marker for int {}
implement Marker for string {}
"#,
        0,
        0,
    );
}

#[test]
fn alias_obscured_duplicate_overlaps() {
    // `type AI = int`: the alias-expanded heads collide; missing the
    // expansion would admit two impls for one concrete type (fails open).
    check_coherence(
        r#"
interface Marker {}

type AI = int

implement Marker for int {}
implement Marker for AI {}
"#,
        1,
        0,
    );
}

#[test]
fn bound_refutes_common_instance() {
    // `implement<T extends Other> Marker for Box<T>` vs
    // `implement Marker for Box<C>`: the unifier pins `T := C`, and `C`
    // provably does not implement `Other` (registry-checked at the
    // realized witness), so the pair is disjoint.
    check_coherence(
        r#"
interface Marker {}
interface Other {}

class Box<T> {
    value: T
}

class C {
    x: int
}

implement<T extends Other> Marker for Box<T> {}
implement Marker for Box<C> {}
"#,
        0,
        0,
    );
}

#[test]
fn satisfied_bound_keeps_overlap() {
    // Same shape, but `C` DOES implement `Other`: the bound holds at the
    // common instance, so the overlap is real.
    check_coherence(
        r#"
interface Marker {}
interface Other {}

class Box<T> {
    value: T
}

class C {
    x: int
    implements Other {}
}

implement<T extends Other> Marker for Box<T> {}
implement Marker for Box<C> {}
"#,
        1,
        0,
    );
}

#[test]
fn orphan_local_type_covers_foreign_interface() {
    // A local class implementing a stdlib interface: covered, no
    // violation (and locally-declared interfaces are always fine).
    check_orphans(
        r#"
class C {
    x: int
    implements baml.ops.Equals {
        function eq(self, other: C) -> bool throws never {
            true
        }
    }
}
"#,
        &[],
    );
}

const BOXED: &str = r#"
interface I {}
class Box<T> { v: T }
class Holder<T> { h: T }
class Plain { n: int }
enum One { Only }
"#;

#[test]
fn tuple_compare_satisfies_a_bound() {
    // A tuple of comparable elements implements `Compare` with no
    // `implements` block, directly and through another block's bound.
    check_coherence(
        &format!(
            r#"{BOXED}
implement<T extends baml.ops.Compare> I for Box<T> {{}}
implement I for Box<(int, int)> {{}}
"#
        ),
        1,
        0,
    );
    check_coherence(
        &format!(
            r#"{BOXED}
interface K {{}}
implement<T extends baml.ops.Compare> K for Holder<T> {{}}
implement<T extends K> I for Box<T> {{}}
implement I for Box<Holder<(int, int)>> {{}}
"#
        ),
        1,
        0,
    );
    check_coherence(
        &format!(
            r#"{BOXED}
implement<T extends baml.ops.Compare> I for Box<T> {{}}
implement I for Box<(Plain, int)> {{}}
"#
        ),
        0,
        0,
    );
}

#[test]
fn bound_no_argument_meets_is_disjoint() {
    // `int` is no class value, and a literal type is not concrete, so
    // neither block below ever covers the `Box` the other names.
    check_coherence(
        &format!(
            r#"{BOXED}
implement<T extends reflect.AnyClass> I for Box<T> {{}}
implement I for Box<int> {{}}
"#
        ),
        0,
        0,
    );
    check_coherence(
        &format!(
            r#"{BOXED}
interface Show {{}}
implement Show for int {{}}
implement<T extends Show> I for Box<T> {{}}
implement I for Box<1> {{}}
"#
        ),
        0,
        0,
    );
}

#[test]
fn sole_variant_is_its_enum() {
    check_coherence(
        &format!(
            r#"{BOXED}
type Sole = One.Only
implement I for Box<One.Only> {{}}
implement I for Box<One> {{}}
implement I for Holder<Sole> {{}}
implement I for Holder<One> {{}}
"#
        ),
        2,
        0,
    );
}

#[test]
fn orphan_foreign_for_foreign_is_violation() {
    // A foreign interface for a foreign type: no local type anywhere in
    // the impl's inputs (E0139).
    check_orphans(
        r#"
implement baml.ops.Equals for baml.iter.Done {}
"#,
        &[None],
    );
}

#[test]
fn orphan_uncovered_param_is_violation() {
    // `implement<T> baml.ops.Equals for T`: the bare param precedes any
    // local type - RFC-2451's covered rule.
    check_orphans(
        r#"
implement<T> baml.ops.Equals for T {}
"#,
        &[Some("T")],
    );
}

/// The E0132 diagnostics of `user` compiled against `lib`, the dependency
/// `app` mounted from its interface blob.
fn mounted_overlap_errors(lib: &str, user: &str) -> Vec<String> {
    let root = std::path::Path::new("/coherence-mounted");
    let mut lib_db = ProjectDatabase::new();
    lib_db.workspace(root);
    lib_db.dependency("app");
    lib_db.file("<builtin>/app/lib.baml", lib);
    let app = lib_db.dependency_named("app");
    let interface = baml_compiler2_hir_ty::package_interface::export_interface(&lib_db, app);
    let blob = baml_artifact::encode(baml_artifact::ArtifactKind::PackageInterface, &interface)
        .expect("serialize app package interface");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.mount("app", blob);
    db.file("main.baml", user);
    baml_db::collect_diagnostics(&db)
        .into_iter()
        .filter(|diagnostic| diagnostic.code() == "E0132")
        .map(|diagnostic| diagnostic.message)
        .collect()
}

#[test]
fn dependency_partner_keeps_tuple_bindings_past_a_disjoint_element() {
    // The local impl's `Iter<(string, T, AI[])>` meets the dependency's
    // `AI = Iter<(int, string, AI[])>` in a union. Their tuples are disjoint
    // at the first element, yet the covering search takes the pair as a
    // possible member, keeping `T := string` from the second element. With
    // `U := T = string`, the dependency impl's `U extends Bound` fails (only
    // `int` implements `Bound`), so the pair is disjoint, however the
    // dependency is served.
    let lib = r#"
interface Iter<X> {}
interface Bound {}
interface Foo<A, B> {}
class Box<T> { value: T }
type AI = Iter<(int, string, AI[])>
implement Bound for int {}
implement<U extends Bound, V> Foo<AI | Box<int> | Box<string>, U> for V {}
"#;
    let user = r#"
class Mine { x: int }
implement<T> app.Foo<app.Iter<(string, T, app.AI[])> | app.Box<T>, T> for Mine {}
"#;
    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new("/coherence-source"));
    db.dependency("app");
    db.file("<builtin>/app/lib.baml", lib);
    db.file("main.baml", user);
    let from_source: Vec<String> = baml_db::collect_diagnostics(&db)
        .into_iter()
        .filter(|diagnostic| diagnostic.code() == "E0132")
        .map(|diagnostic| diagnostic.message)
        .collect();
    assert_eq!(from_source, Vec::<String>::new());
    assert_eq!(mounted_overlap_errors(lib, user), Vec::<String>::new());
}

#[test]
fn source_impls_of_a_mounted_interface_overlap() {
    let user = r#"
class Mine {}
implement app.Show for Mine {}
implement app.Show for Mine {}
"#;
    assert_eq!(
        mounted_overlap_errors("interface Show {}", user),
        ["overlapping interface implementations for the same receiver/interface"]
    );
}
