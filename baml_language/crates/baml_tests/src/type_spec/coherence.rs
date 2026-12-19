use baml_db::ProjectDatabase;

use crate::engine::TestDbExt;

fn user_package(db: &ProjectDatabase, file: baml_base::SourceFile) -> baml_base::SourceRoot {
    baml_compiler2_hir::file_package::file_package(db, file).root
}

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

#[track_caller]
fn check_orphans(source: &str, expected: &[Option<&str>]) {
    let mut db = crate::compiler2_tir::support::make_db();
    let file = db.file("test.baml", source);
    let pkg = user_package(&db, file);
    let got: Vec<Option<String>> = baml_compiler2_hir_ty::impls::package_impl_locs(&db, pkg)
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

#[test]
fn duplicate_in_body_impls_overlap() {
    check_coherence(
        r#"
interface Marker {}

class C {
    x int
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
    check_coherence(
        r#"
interface Marker {}

class Pair<A, B> {
    a A
    b B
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
    check_coherence(
        r#"
interface Marker {}
interface Other {}

class Box<T> {
    value T
}

class C {
    x int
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
    check_coherence(
        r#"
interface Marker {}
interface Other {}

class Box<T> {
    value T
}

class C {
    x int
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
    check_orphans(
        r#"
class C {
    x int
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

#[test]
fn orphan_foreign_for_foreign_is_violation() {
    check_orphans(
        r#"
implement baml.ops.Equals for baml.iter.Done {}
"#,
        &[None],
    );
}

#[test]
fn orphan_uncovered_param_is_violation() {
    check_orphans(
        r#"
implement<T> baml.ops.Equals for T {}
"#,
        &[Some("T")],
    );
}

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
fn mounted_partner_keeps_tuple_bindings_past_a_disjoint_element() {
    let lib = r#"
interface Iter<X> {}
interface Bound {}
interface Foo<A, B> {}
class Box<T> { value T }
type AI = Iter<(int, string, AI[])>
implement Bound for int {}
implement<U extends Bound, V> Foo<AI | Box<int> | Box<string>, U> for V {}
"#;
    let user = r#"
class Mine { x int }
implement<T> app.Foo<app.Iter<(string, T, app.AI[])> | app.Box<T>, T> for Mine {}
"#;
    assert_eq!(mounted_overlap_errors(lib, user), Vec::<String>::new());
}
