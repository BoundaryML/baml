//! Phase 6 tests: generic type-variable binding and builtin member resolution.
//!
//! The four leading matrices consolidate builtin/media return types and
//! receiver-specific missing-member diagnostics. The remaining tests retain
//! their focused optional-call, container-establishment, and inference cases.

use super::support::{expr_type_in_function, make_db, render_tir};
use crate::engine::TestDbExt;

#[test]
fn nested_nullable_structure() {
    // Pin the inferred types as well as diagnostics: an Error result can
    // otherwise suppress the return mismatch and make a broken lookup pass.
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class G { text string }
type MaybeG = G?
type NestedG = MaybeG | null
type JustNull = null
type PlainG = G
type SameG = PlainG | G
type MaybeCallback = (() -> string throws never)?
type MaybeInts = int[]?
type Key = int
type Recursive = (Recursive | null)[] | null

function map_get(m: map<string, G?>) -> string { m.get("k")?.text ?? "" }
function array_at(xs: G?[]) -> string { xs.at(0)?.text ?? "" }
function alias_field(g: NestedG?) -> string { g?.text ?? "" }
function alias_null(g: G | JustNull) -> string { g?.text ?? "" }
function alias_call(f: MaybeCallback?) -> string { f?.() ?? "" }
function alias_index(xs: MaybeInts?) -> int { xs?.[0] ?? 0 }
function plain_alias(g: PlainG) -> string { g?.text }
function duplicate_alias(g: SameG) -> string { g.text }
function coalesce(g: NestedG?) -> G { g ?? G { text: "" } }
function generic<T>(move x: T) -> T? { x }
function inferred(move g: G?) -> string { generic(move g)?.text ?? "" }
function nonnullable_index(xs: int[], key: Key) -> int { xs?.[key] }
function recursive(xs: Recursive) -> int? { xs?.length() }
function fresh(c: bool) -> int {
    let v = (if (c) { 1 } else { null }) ?? 2;
    v
}
function capture(text: string) -> string {
    let m = baml.regex.new("(a)").match_once(text);
    if let found: baml.regex.Match = m {
        found.groups.at(1)?.text ?? ""
    } else { "" }
}
"#,
    );
    let tir = render_tir(&db, file);
    // Only the deliberately non-null `plain_alias` has a needless-chain
    // diagnostic; an alias to null must count as nullable too.
    assert_eq!(
        tir.matches("!!").count(),
        1,
        "unexpected diagnostics:\n{tir}"
    );
    assert!(tir.contains("`g?.text` is unnecessary"), "{tir}");
    for (name, expr) in [
        ("map_get", "m.get(\"k\")?.text ?? \"\""),
        ("array_at", "xs.at(0)?.text ?? \"\""),
        ("alias_field", "g?.text ?? \"\""),
        ("alias_null", "g?.text ?? \"\""),
        ("alias_call", "f?.() ?? \"\""),
        ("duplicate_alias", "g.text"),
        ("inferred", "generic(g)?.text ?? \"\""),
        ("capture", "found.groups.at(1)?.text ?? \"\""),
    ] {
        assert_eq!(
            expr_type_in_function(&db, file, name, expr),
            "string",
            "{name}:\n{tir}"
        );
    }
    assert_eq!(
        expr_type_in_function(&db, file, "alias_index", "xs?.[0] ?? 0"),
        "int"
    );
    assert_eq!(
        expr_type_in_function(&db, file, "coalesce", "g ?? G { text: \"\" }"),
        "user.G"
    );
    // Optional-chain boundary and link nodes share their display spelling.
    assert!(tir.contains("g?.text : string\n"), "{tir}");
    assert!(tir.contains("xs?.[key] : int\n"), "{tir}");
    assert!(tir.contains("xs?.length() : int | null\n"), "{tir}");
    assert_eq!(expr_type_in_function(&db, file, "fresh", "v"), "int");
}

#[test]
fn builtin_container_string_method_matrix() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
// array_length_returns_int
function array_length_returns_int(arr: int[]) -> int { arr.length() }

// array_at_returns_element_type_int
function array_at_returns_element_type_int(arr: int[]) -> int? { arr.at(0) }

// array_at_returns_element_type_string
function array_at_returns_element_type_string(arr: string[]) -> string? { arr.at(0) }

// array_join_returns_string
function array_join_returns_string(arr: string[]) -> string { arr.join(",") }

// map_keys_returns_key_type_iterator
function map_keys_returns_key_type_iterator(m: map<string, int>) -> baml.iter.Iterator<Item = string, Error = never> { m.keys() }

// map_values_returns_value_type_iterator
function map_values_returns_value_type_iterator(m: map<string, int>) -> baml.iter.Iterator<Item = int, Error = never> { m.values() }

// map_has_returns_bool
function map_has_returns_bool(m: map<string, int>) -> bool { m.has("x") }

// map_length_returns_int
function map_length_returns_int(m: map<string, int>) -> int { m.length() }

// string_length_returns_int
function string_length_returns_int(s: string) -> int { s.length() }

// string_split_returns_string_array
function string_split_returns_string_array(s: string) -> string[] { s.split(",") }

// string_includes_returns_bool
function string_includes_returns_bool(s: string) -> bool { s.includes("ell") }

// string_to_lower_case_returns_string
function string_to_lower_case_returns_string(s: string) -> string { s.to_lower_case() }

// let_inferred_from_array_length
function let_inferred_from_array_length(arr: int[]) -> int {
    let len = arr.length()
    len
}

// let_inferred_from_array_at
function let_inferred_from_array_at(arr: int[]) -> int? {
    let x = arr.at(0)
    x
}

// let_inferred_from_map_keys
function let_inferred_from_map_keys(m: map<string, int>) -> baml.iter.Iterator<Item = string, Error = never> {
    let keys = m.keys()
    keys
}

// snapshot_builtin_method_calls: retain the multi-call/unused-result context.
function snapshot_builtin_method_calls(
    arr: string[],
    m: map<string, int>,
    s: string,
) -> int {
    let len = arr.length()
    let keys = m.keys()
    let parts = s.split(",")
    len
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file));
}

#[test]
fn media_instance_method_matrix() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
// image_url_returns_optional_string
function image_url_returns_optional_string(img: image) -> string? { img.url() }

// image_base64_returns_string
function image_base64_returns_string(img: image) -> string { img.base64() }

// image_mime_type_returns_optional_string
function image_mime_type_returns_optional_string(img: image) -> string? { img.mime_type() }

// pdf_url_returns_optional_string
function pdf_url_returns_optional_string(doc: pdf) -> string? { doc.url() }

// audio_base64_returns_string
function audio_base64_returns_string(a: audio) -> string { a.base64() }

// video_name_returns_optional_string
function video_name_returns_optional_string(v: video) -> string? { v.name() }
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file));
}

#[test]
fn media_static_constructor_matrix() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
// image_static_from_url
function image_static_from_url() -> image { image.from_url("example.com/img.png", null) }

// pdf_static_from_base64
function pdf_static_from_base64() -> pdf { pdf.from_base64("base64data", null) }

// audio_static_from_file
function audio_static_from_file() -> audio { audio.from_file("song.mp3", null) }

// video_static_from_url
function video_static_from_url() -> video { video.from_url("example.com/v.mp4", null) }
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file));
}

#[test]
fn builtin_missing_method_matrix() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
// image_missing_method_produces_unresolved_member
function image_missing_method(img: image) -> int { img.nonexistent() }

// array_missing_method_produces_unresolved_member
function array_missing_method(arr: int[]) -> int { arr.nonexistent() }

// map_missing_method_produces_unresolved_member
function map_missing_method(m: map<string, int>) -> int { m.bogus() }

// string_missing_method_produces_unresolved_member
function string_missing_method(s: string) -> int { s.doesNotExist() }
"#,
    );
    let output = render_tir(&db, file);
    for expected in [
        "type `image` has no member `nonexistent`",
        "type `int[]` has no member `nonexistent`",
        "type `map<string, int>` has no member `bogus`",
        "type `string` has no member `doesNotExist`",
    ] {
        assert!(
            output.contains(expected),
            "missing receiver/member-specific diagnostic `{expected}`:\n{output}"
        );
    }
}

#[test]
fn user_defined_array_does_not_bridge_like_builtin_array() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Array<T> {}

function keep<T>(value: Array<T>, fallback: T) -> T {
    fallback
}

function f(xs: int[]) -> int {
    return keep(xs, 0)
}
"#,
    );

    let tir = render_tir(&db, file);
    assert!(
        tir.contains("type mismatch: expected Array<int>, got int[]"),
        "expected nominal user.Array<T> to stay distinct from builtin int[], got:\n{tir}"
    );
}

// ── Optional call (?.()) type inference ──────────────────────────────────────

#[test]
fn optional_call_basic() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(callback: ((x: int) -> int throws never)?) -> int? {
    return callback?.(42)
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(callback: ((x: int) -> int throws never) | null) -> int | null throws never {
      { : never
        return callback?.(42) : int | null
      }
    }
    ");
}

#[test]
fn optional_call_generic_map() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(arr: int[]?) -> int[]? {
    return arr?.map?.((x: int) -> int { x + 1 })
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(arr: int[] | null) -> int[] | null throws never {
      { : never
        return arr?.map?.((x: int) -> int { ... }) : int[] | null
      }
    }
    lambda user.f {
    }
    ");
}

#[test]
fn direct_optional_method_call_generic_map() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(arr: int[]?) -> int[]? {
    return arr?.map((x) -> { x + 1 })
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(arr: int[] | null) -> int[] | null throws never {
      { : never
        return arr?.map((x) -> { ... }) : int[] | null
      }
    }
    lambda user.f {
    }
    ");
}

#[test]
fn optional_call_arg_type_checking() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(callback: ((x: int) -> int throws never)?) -> int? {
    return callback?.("wrong")
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @r#"
    function user.f(callback: ((x: int) -> int throws never) | null) -> int | null throws never {
      { : never
        return callback?.("wrong") : int | null
      }
      !! 87..94: type mismatch: expected int, got "wrong"
    }
    "#);
}

#[test]
fn optional_call_checks_higher_order_function_arguments() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function demo(cb: (((x: int) -> int throws never) -> int throws never)?) -> int? throws never {
  let risky = (x: int) -> int throws string {
    throw "boom"
  }

  cb?.(risky)
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @r#"
    function user.demo(cb: (((x: int) -> int throws never) -> int throws never) | null) -> int | null throws never {
      { : int | null
        let risky = : (x: int) -> int throws string
          (x: int) -> int throws string { ... } : (x: int) -> int throws string
            {
              throw "boom"
            }
        cb?.(risky) : int | null
      }
      !! 172..177: type mismatch: expected (x: int) -> int throws never, got (x: int) -> int throws string
    }
    lambda user.demo {
    }
    "#);
}

#[test]
fn optional_call_through_type_alias() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
type MaybeFn = ((x: int) -> int throws never)?
function f(callback: MaybeFn) -> int? {
    return callback?.(42)
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    type user.MaybeFn = ((x: int) -> int throws never) | null
    function user.f(callback: user.MaybeFn) -> int | null throws never {
      { : never
        return callback?.(42) : int | null
      }
    }
    ");
}

#[test]
fn optional_field_access_through_type_alias() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class User { name string }
type MaybeUser = User?
function f(u: MaybeUser) -> string? {
    return u?.name
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    class user.User {
      name: string
    }
    type user.MaybeUser = user.User | null
    function user.f(u: user.MaybeUser) -> string | null throws never {
      { : never
        return u?.name : string | null
      }
    }
    ");
}

#[test]
fn optional_index_through_type_alias() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
type MaybeInts = int[]?
function f(xs: MaybeInts) -> int? {
    return xs?.[0]
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    type user.MaybeInts = int[] | null
    function user.f(xs: user.MaybeInts) -> int | null throws never {
      { : never
        return xs?.[0] : int | null
      }
    }
    ");
}

#[test]
fn optional_call_expected_nonoptional_still_mismatches() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(cb: ((x: int) -> int throws never)?) -> int {
    return cb?.(1)
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(cb: ((x: int) -> int throws never) | null) -> int throws never {
      { : never
        return cb?.(1) : int | null
      }
      !! 69..76: type mismatch: expected int, got int | null
    }
    ");
}

#[test]
fn optional_call_nullable_return_preserves_phase0() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(cb: ((x: int) -> string? throws never)?) -> string? {
    return cb?.(1)
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(cb: ((x: int) -> string | null throws never) | null) -> string | null throws never {
      { : never
        return cb?.(1) : string | null
      }
    }
    ");
}

#[test]
fn optional_call_null_short_circuit_still_checks_args() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f() -> null {
    let cb = null
    return cb?.(unknown_name)
}
"#,
    );
    let output = render_tir(&db, file);
    assert!(
        output.contains("unresolved name: unknown_name"),
        "Expected unresolved-name diagnostic from argument inference, got:\n{output}"
    );
}

#[test]
fn optional_call_null_short_circuit_does_not_emit_call_diagnostics() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f() -> null {
    let cb = null
    return cb?.(1, 2)
}
"#,
    );
    let output = render_tir(&db, file);
    assert!(
        !output.contains("argument(s)"),
        "Did not expect call-site arity diagnostics for statically-null optional call, got:\n{output}"
    );
}

#[test]
fn optional_call_null_short_circuit_respects_expected() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f() -> int {
    let cb = null
    return cb?.(1)
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f() -> int throws never {
      { : never
        let cb = null : null
        return cb?.(1) : null | !error
      }
      !! 52..54: `never` is not a function — it cannot be called
    }
    ");
}

#[test]
fn optional_push_establishes_element_type() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f() -> null {
    let xs = []
    xs?.push?.(1)
    xs.push("a")
    return null
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @r#"
    function user.f() -> null throws never {
      { : never
        let xs = [] : int[]
        xs?.push?.(1) : int
        xs.push("a") : int
        return null : null
      }
      !! 70..73: type mismatch: expected int, got "a"
    }
    "#);
}

#[test]
fn empty_array_reassignment_keeps_declared_element_type() {
    // Regression: `x = []` must not drop `x`'s declared `int[]`. The assigned
    // empty would otherwise become an adoptable evolving-never local, and a
    // later `push` would establish a wrong element type under the declared one
    // (unsound). `push("hello")` must be rejected against the retained `int[]`.
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f() -> null {
    let x: int[] = [1]
    x = []
    x.push("hello")
    return null
}
"#,
    );
    let tir = render_tir(&db, file);
    // hir_ty keeps literal grain in mismatch payloads (ruled render family).
    assert!(
        tir.contains("type mismatch: expected int, got \"hello\""),
        "expected `x.push(\"hello\")` to be rejected after `x = []`; got:\n{tir}"
    );
}

#[test]
fn generic_construction_cannot_infer_param_from_empty_field() {
    // Regression (F6): constructing a generic class whose parameter no field
    // determines — here `T` from `Box { items: [] }` — must report `cannot infer
    // type parameter`, not silently produce an unspecialized `Box`. The
    // unspecialized form would otherwise reach MIR lowering carrying a bare type
    // variable and trip `tir2_to_template`'s `unreachable!`; the diagnostic keeps
    // the program out of lowering (which only runs error-free).
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Box<T> {
    items: T[]
}
function f() -> int {
    let b = Box { items: [] }
    0
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("cannot infer type parameter `T`"),
        "expected `Box {{ items: [] }}` to report an uninferrable `T`; got:\n{tir}"
    );
}

#[test]
fn container_param_default_element_error_reported_once() {
    // Regression (H1): a container-literal param default with a mismatched
    // element must report the element error exactly once. The default was
    // previously typed twice (infer then check), duplicating the diagnostic.
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Money { cents: bigint }
function pay(items: Money[] = [Money { cents: 1 }]) -> int { 0 }
"#,
    );
    let tir = render_tir(&db, file);
    let count = tir.matches("expected bigint, got 1").count();
    assert_eq!(
        count, 1,
        "param-default element mismatch must be reported once; got {count}:\n{tir}"
    );
}

#[test]
fn generic_construction_reports_phantom_param() {
    // A class type parameter used by no field is a phantom that construction
    // cannot determine: the slot is unsolved at finalize, and an unsolved
    // instantiation slot is E0002 wherever it was minted (a written argument
    // or an annotation is what determines it). A field-constrained param
    // infers from its field and is not reported.
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Pair<T, U> {
    first: T[]
}
function f() -> int {
    let p = Pair { first: [1] }
    0
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("cannot infer type parameter `U`"),
        "phantom param `U` (used by no field) is unsolved and must be reported; got:\n{tir}"
    );
    assert!(
        !tir.contains("cannot infer type parameter `T`"),
        "field-determined `T` must infer from `first: [1]`; got:\n{tir}"
    );
}

#[test]
fn assignment_nested_empty_container_adopts_declared_type() {
    // Regression (M2): reassigning a nested empty literal to a declared
    // nested-container local adopts the declared element types *recursively* —
    // the inner `[]` must not leak an unresolved element type under `int[][]`.
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f() -> null {
    let x: int[][] = [[1]]
    x = [[]]
    return null
}
"#,
    );
    let tir = render_tir(&db, file);
    // The outer renders `int[][]` only if the inner `[]` adopted `int[]`;
    // without recursive adoption it would render the evolving-never `_[][]`.
    assert!(
        tir.contains("x = [[]] : int[][]"),
        "`x = [[]]` should adopt the declared `int[][]` recursively; got:\n{tir}"
    );
}

#[test]
fn catch_handler_empty_array_adopts_expected_type() {
    // Regression (M1): in a checking position a catch handler body adopts the
    // expected type — an empty `[]` handler becomes the declared element type,
    // not `unknown`.
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
enum Err { Boom }
function risky(x: int) -> int[] throws Err {
    if x == 0 { throw Err.Boom }
    return [1]
}
function f() -> int[] {
    return risky(0) catch (e) {
        Err.Boom => []
    }
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("[] : int[]"),
        "catch handler `[]` should adopt `int[]`; got:\n{tir}"
    );
}

#[test]
fn direct_optional_push_establishes_element_type() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f() -> null {
    let xs = []
    xs?.push(1)
    xs.push("a")
    return null
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @r#"
    function user.f() -> null throws never {
      { : never
        let xs = [] : int[]
        xs?.push(1) : int
        xs.push("a") : int
        return null : null
      }
      !! 68..71: type mismatch: expected int, got "a"
    }
    "#);
}

#[test]
fn optional_push_returns_optional_int() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(mut xs: int[]?) -> int? {
    return xs?.push?.(2)
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(xs: int[] | null) -> int | null throws never {
      { : never
        return xs?.push?.(2) : int | null
      }
    }
    ");
}

#[test]
fn push_establishment_updates_let_binding_type_for_function_values() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function cb() -> int {
    return 1
}

function f() -> null {
    let callbacks = []
    callbacks.push(cb)
    return null
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.cb() -> int throws never {
      { : never
        return 1 : 1
      }
    }
    function user.f() -> null throws never {
      { : never
        let callbacks = [] : (() -> int throws never)[]
        callbacks.push(cb) : int
        return null : null
      }
    }
    ");
}

#[test]
fn optional_push_inner_callee_stays_optional_callable() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(mut xs: int[]?) -> int? {
    return xs?.push?.(2)
}
"#,
    );
    assert_eq!(
        expr_type_in_function(&db, file, "f", "xs?.push"),
        // hir_ty peels the chain null and binds the receiver on the callee
        // value (the ruled chain-callee-peel family).
        "(move item: int) -> int throws never"
    );
}

#[test]
fn named_wrapper_value_preserves_effect_param() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function wrap(cb: (x: int) -> string) -> string {
    return cb(1)
}

function f() -> null {
    let g = wrap
    g
    return null
}
"#,
    );
    assert_eq!(
        expr_type_in_function(&db, file, "f", "g"),
        // hir_ty instantiates value-refs at the reference (the S16 ruled
        // "tir-uninstantiated" render family): the unused effect param
        // solves to `never`.
        "(cb: (x: int) -> string throws never) -> string throws never"
    );
}

#[test]
fn named_wrapper_value_that_catches_callback_has_never_callable_throws() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function wrap(cb: (x: int) -> string) -> string {
    cb(1) catch (e) { _ => "fallback" }
}

function f() -> null {
    let g = wrap
    g
    return null
}
"#,
    );
    assert_eq!(
        expr_type_in_function(&db, file, "f", "g"),
        // hir_ty instantiates the effect param at the value ref (ruled family).
        "(cb: (x: int) -> string throws never) -> string throws never"
    );
}

#[test]
fn returned_wrapper_value_preserves_explicit_callback_throws() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function forward(cb: (x: int) -> int throws string) -> int {
    return cb(1)
}

function make() -> ((cb: (x: int) -> int throws string) -> int throws string) {
    return forward
}

function f() -> null {
    let g = make()
    g
    return null
}
"#,
    );
    assert_eq!(
        expr_type_in_function(&db, file, "f", "g"),
        "(cb: (x: int) -> int throws string) -> int throws string"
    );
}

#[test]
fn catch_wrapped_wrapper_value_preserves_callable_throws() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function wrap(cb: () -> int throws string) -> int {
    return cb() catch (e) {
        _ => wrap(cb)
    }
}

function f() -> null {
    let g = wrap
    g
    return null
}
"#,
    );
    assert_eq!(
        expr_type_in_function(&db, file, "f", "g"),
        // The catch-all discharges every fact, so the instantiated surface
        // is `throws never` (hir_ty; more precise than TIR's symbolic form).
        "(cb: () -> int throws string) -> int throws never"
    );
}

#[test]
fn bound_method_value_preserves_declared_throws() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Worker {
    factor int

    function risky(self, value: int) -> int throws string {
        if (value < 0) { throw "negative" }
        self.factor * value
    }
}

function f(worker: Worker) -> null {
    let cb = worker.risky
    cb
    return null
}
"#,
    );
    assert_eq!(
        expr_type_in_function(&db, file, "f", "cb"),
        "(value: int) -> int throws string"
    );
}

#[test]
fn builtin_member_value_preserves_declared_throws() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(file: baml.fs.File) -> null {
    let read = file.read
    read
    return null
}
"#,
    );
    let ty = expr_type_in_function(&db, file, "f", "read");
    assert!(
        ty.starts_with("(limit: int) -> uint8array | null throws "),
        "expected builtin member value to preserve declared throws, got `{ty}`"
    );
    assert!(
        ty.contains("Io"),
        "expected builtin member value throws surface to reference Io, got `{ty}`"
    );
}

#[test]
fn builtin_map_method_value_preserves_callback_surface() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(xs: int[]) -> null {
    let m = xs.map
    m
    return null
}
"#,
    );
    assert_eq!(
        expr_type_in_function(&db, file, "f", "m"),
        // A standalone generic-method value has no call to solve `U`/`E`:
        // the value slot `U` stays the error sentinel (the unspecialized
        // value report owns it), while `E` occurs only in `throws`
        // positions, so it is an effect and its empty default is `never`.
        "(f: (int) -> !error throws never) -> !error[] throws never"
    );
}

#[test]
fn wrapper_value_around_builtin_map_preserves_callback_surface() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function builtin_map(cb: (value: int) -> int, values: int[]) -> int[] {
    return values.map(cb)
}

function f() -> null {
    let g = builtin_map
    g
    return null
}
"#,
    );
    assert_eq!(
        expr_type_in_function(&db, file, "f", "g"),
        // Effect param instantiated at the value ref (ruled family).
        "(cb: (value: int) -> int throws never, values: int[]) -> int[] throws never"
    );
}

#[test]
fn lambda_value_preserves_explicit_throws() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f() -> null {
    let risky = (x: int) -> int throws string {
        if (x < 0) { throw "negative" }
        x
    }
    risky
    return null
}
"#,
    );
    assert_eq!(
        expr_type_in_function(&db, file, "f", "risky"),
        "(x: int) -> int throws string"
    );
}

#[test]
fn stored_lambda_with_omitted_throws_infers_throws_in_expr_type() {
    // An UNANNOTATED lambda infers its throws surface from its body — a
    // lambda throws what it throws (BEP-034 middleware relies on this for
    // body wraps like `() -> { original() }` where the throws is the
    // enclosing fn's generic `E`). The stored value's type carries the
    // inferred, concrete surface instead of a blanket `never`.
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f() -> null {
    let risky = (x: int) -> int {
        throw "boom"
    }
    risky
    return null
}
"#,
    );
    // FLIPPED: an INFERRED throws surface keeps literal grain (the
    // spec's callback_effect_param_flows_through fixture pins it; TIR
    // diverged by widening thrown literals at the surface).
    assert_eq!(
        expr_type_in_function(&db, file, "f", "risky"),
        "(x: int) -> int throws \"boom\""
    );
}

#[test]
fn returned_triple_nested_lambda_reads_cleanly() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f() -> null {
    let triple = () -> {
        let middle = () -> {
            let inner = (n: int) -> int { n }
            inner
        }
        middle
    }
    triple
    return null
}
"#,
    );
    assert_eq!(
        expr_type_in_function(&db, file, "f", "triple"),
        "() -> (() -> ((n: int) -> int throws never) throws never) throws never"
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f() -> null throws never {
      { : never
        let triple = : () -> (() -> ((n: int) -> int throws never) throws never) throws never
          () -> { ... } : () -> (() -> ((n: int) -> int throws never) throws never) throws never
            {
              let middle = ...
                () -> { ... }
                  {
                    let inner = ...
                      (n: int) -> int { ... }
                        {
                          n
                        }
                    inner
                  }
              middle
            }
        triple : () -> (() -> ((n: int) -> int throws never) throws never) throws never
        return null : null
      }
    }
    lambda user.f {
    }
    lambda user.f {
    }
    lambda user.f {
    }
    ");
}

#[test]
fn returned_quadruple_nested_lambda_reads_cleanly() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f() -> null {
    let quadruple = () -> {
        let third = () -> {
            let second = () -> {
                let first = (n: int) -> int { n }
                first
            }
            second
        }
        third
    }
    quadruple
    return null
}
"#,
    );
    assert_eq!(
        expr_type_in_function(&db, file, "f", "quadruple"),
        "() -> (() -> (() -> ((n: int) -> int throws never) throws never) throws never) throws never"
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f() -> null throws never {
      { : never
        let quadruple = : () -> (() -> (() -> ((n: int) -> int throws never) throws never) throws never) throws never
          () -> { ... } : () -> (() -> (() -> ((n: int) -> int throws never) throws never) throws never) throws never
            {
              let third = ...
                () -> { ... }
                  {
                    let second = ...
                      () -> { ... }
                        {
                          let first = ...
                            (n: int) -> int { ... }
                              {
                                n
                              }
                          first
                        }
                    second
                  }
              third
            }
        quadruple : () -> (() -> (() -> ((n: int) -> int throws never) throws never) throws never) throws never
        return null : null
      }
    }
    lambda user.f {
    }
    lambda user.f {
    }
    lambda user.f {
    }
    lambda user.f {
    }
    ");
}

#[test]
fn plain_push_fast_path_still_checked_against_expected() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(mut xs: int[]) -> string {
    return xs.push(1)
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(xs: int[]) -> string throws never {
      { : never
        return xs.push(1) : int
      }
      !! 50..60: type mismatch: expected string, got int
    }
    ");
}

#[test]
fn optional_push_fast_path_still_checked_against_expected() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(mut xs: int[]?) -> string {
    return xs?.push?.(1)
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(xs: int[] | null) -> string throws never {
      { : never
        return xs?.push?.(1) : int | null
      }
      !! 51..64: type mismatch: expected string, got int | null
    }
    ");
}

#[test]
fn optional_call_lambda_contextual_typing() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(arr: int[]?) -> int[]? {
    return arr?.map?.((x) -> { x + 1 })
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(arr: int[] | null) -> int[] | null throws never {
      { : never
        return arr?.map?.((x) -> { ... }) : int[] | null
      }
    }
    lambda user.f {
    }
    ");
}

#[test]
fn optional_call_lambda_with_explicit_types() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(arr: int[]?) -> int[]? {
    return arr?.map?.((x: int) -> int { x + 1 })
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(arr: int[] | null) -> int[] | null throws never {
      { : never
        return arr?.map?.((x: int) -> int { ... }) : int[] | null
      }
    }
    lambda user.f {
    }
    ");
}

#[test]
fn optional_call_builtin_string_method() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(s: string?) -> string[]? {
    return s?.split?.(",")
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @r#"
    function user.f(s: string | null) -> string[] | null throws never {
      { : never
        return s?.split?.(",") : string[] | null
      }
    }
    "#);
}

#[test]
fn optional_call_builtin_map_method() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(m: map<string, int>?) -> baml.iter.Iterator<Item = string, Error = never>? {
    return m?.keys?.()
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(m: map<string, int> | null) -> baml.iter.Iterator<Error = never, Item = string> | null throws never {
      { : never
        return m?.keys?.() : baml.iter.Iterator<Error = never, Item = string> | null
      }
    }
    ");
}

#[test]
fn optional_call_unnecessary_chaining_diagnostic() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(callback: (x: int) -> int) -> int? {
    return callback?.(42)
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(callback: (x: int) -> int throws __effect_param_0) -> int | null throws never {
      { : never
        return callback?.(42) : int
      }
      !! 60..74: did you mean `callback(42)`? `callback?.(42)` is unnecessary, because `callback` cannot be null
    }
    ");
}

#[test]
fn parenthesized_optional_method_call_breaks_chain() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class User {
    function getName(self) -> string { self.name }
    name string
}

function f(u: User?) -> string {
    return (u?.getName)()
}
"#,
    );
    let output = render_tir(&db, file);
    // hir_ty types the failed call with the error sentinel
    // (replace-with-error; TIR used `unknown`).
    assert!(
        output.contains("}() : !error"),
        "Expected broken-chain call result in output, got:\n{output}"
    );
    assert!(
        output.contains("cannot be called"),
        "Expected broken-chain call diagnostic, got:\n{output}"
    );
}

#[test]
fn optional_call_arity_mismatch() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(callback: ((x: int) -> int throws never)?) -> int? {
    return callback?.(1, 2)
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(callback: ((x: int) -> int throws never) | null) -> int | null throws never {
      { : never
        return callback?.(1, 2) : int | null
      }
      !! 76..92: expected 1 argument(s), got 2
    }
    ");
}

#[test]
fn index_assignment_establishment_updates_let_binding_type() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f() -> int {
    let xs = []
    xs[0] = 1
    return xs[0]
}
"#,
    );
    let output = render_tir(&db, file);

    // hir_ty types the evolving empty through inference vars - the binding
    // solves straight to `int[]` (no separate evolving display).
    assert!(
        output.contains("let xs = [] : int[]"),
        "expected indexed assignment to sync the let binding type, got:\n{output}"
    );
    assert!(
        !output.contains("type mismatch"),
        "did not expect indexed assignment establishment to produce a mismatch, got:\n{output}"
    );
}

#[test]
fn lambda_body_container_establishment_does_not_leak_to_parent_scope() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f() -> int {
    let xs = []
    let _f = () -> int {
        let xs = []
        xs.push("inner")
        0
    }
    xs.push(1)
    return xs[0]
}
"#,
    );
    let output = render_tir(&db, file);

    // hir_ty solves the parent's evolving empty to `int[]` directly.
    assert!(
        output.contains("let xs = [] : int[]"),
        "expected parent xs binding to be established by parent push, got:\n{output}"
    );
    assert!(
        !output.contains("type mismatch"),
        "lambda-local container establishment should not affect parent xs, got:\n{output}"
    );
}

#[test]
fn for_body_container_assignment_establishes_outer_type() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f() -> int {
    let xs = []
    for (let n in []) {
        xs.push("not guaranteed")
    }
    xs.push(1)
    return xs[0]
}
"#,
    );
    let output = render_tir(&db, file);

    // hir_ty solves the element from the FIRST establishment (string) and
    // re-judges the later push at finalize with literal grain.
    assert!(
        output.contains("let xs = [] : string[]"),
        "expected xs to be established by the first push in the loop body, got:\n{output}"
    );
    assert!(
        output.contains("type mismatch: expected string, got 1"),
        "post-loop push should be checked against the loop-established element type, got:\n{output}"
    );
}

#[test]
fn refutable_array_pattern_is_rejected_in_for_binding() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(rows: int[][]) -> int {
    let total = 0
    for (let [let x] in rows) {
        total += x
    }
    return total
}
"#,
    );
    let output = render_tir(&db, file);

    assert!(
        output.contains("refutable pattern in for-let binding"),
        "exact array pattern in for-let should be rejected as refutable, got:\n{output}"
    );
}

#[test]
fn or_pattern_same_binding_with_conflicting_types_is_rejected() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class A {
    field int
}

class B {
    field string
}

function f(value: A | B) -> int {
    match (value) {
        A { field: let x } | B { field: let x } => 1
    }
}
"#,
    );
    let output = render_tir(&db, file);

    assert!(
        output.contains("Or-pattern alternatives bind `x` with conflicting types"),
        "same or-pattern binding name with incompatible types should be rejected, got:\n{output}"
    );
}

#[test]
fn class_destructure_unknown_field_in_let_reports_field_error() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Point {
    value int
}

function f() -> int {
    let Point { valeu } = Point { value: 1 }
    valeu
    return 0
}
"#,
    );
    let output = render_tir(&db, file);

    assert!(
        output.contains("class `Point` has no field `valeu`"),
        "unknown field in let-pattern should be diagnosed at the pattern, got:\n{output}"
    );
    assert!(
        output.contains("Did you mean `value`?"),
        "unknown let-pattern field should include typo suggestion, got:\n{output}"
    );
    assert!(
        !output.contains("unresolved name: valeu"),
        "unknown field pattern should not cascade into unresolved binding errors, got:\n{output}"
    );
}

#[test]
fn class_destructure_unknown_field_in_match_does_not_make_next_arm_unreachable() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Point {
    x int
    y int
}

function f(p: Point) -> string {
    match (p) {
        Point { xx: 5 } => "a",
        Point { x, y } => "b",
    }
}
"#,
    );
    let output = render_tir(&db, file);

    assert!(
        output.contains("class `Point` has no field `xx`"),
        "unknown field in match-pattern should be diagnosed, got:\n{output}"
    );
    assert!(
        !output.contains("unreachable arm"),
        "unknown class field should not collapse the arm into an irrefutable class pattern, got:\n{output}"
    );
}

/// Ensures an unknown-field arm suppresses usefulness diagnostics.
#[test]
fn class_destructure_unknown_field_arm_does_not_emit_non_exhaustive_match() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class A {
    value int
}

class B {
    value int
}

function f(v: A | B) -> string {
    match (v) {
        A { valeu: 1 } => "a",
        B { value } => "b",
    }
}
"#,
    );
    let output = render_tir(&db, file);

    assert!(
        output.contains("class `A` has no field `valeu`"),
        "unknown field in match-pattern should be diagnosed, got:\n{output}"
    );
    assert!(
        !output.contains("non-exhaustive match"),
        "invalid match arms should suppress dependent non-exhaustive diagnostics, got:\n{output}"
    );
}

#[test]
fn class_destructure_unknown_field_in_for_binding_reports_field_error() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Item {
    value int
}

function f(items: Item[]) -> int {
    for (let Item { valeu } in items) {
        valeu
    }
    return 0
}
"#,
    );
    let output = render_tir(&db, file);

    assert!(
        output.contains("class `Item` has no field `valeu`"),
        "unknown field in for-binding pattern should be diagnosed, got:\n{output}"
    );
    assert!(
        output.contains("Did you mean `value`?"),
        "unknown for-binding field should include typo suggestion, got:\n{output}"
    );
    assert!(
        !output.contains("unresolved name: valeu"),
        "for-binding unknown fields should not cascade into unresolved-name diagnostics, got:\n{output}"
    );
}

#[test]
fn mixed_or_pattern_preserves_partial_expected_type_for_generic_return() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class A {
    field int
}

function produce<T>() -> T {
    throw "boom"
}

function f() -> int {
    let A { field } | [..let field] = produce()
    return field
}
"#,
    );
    let output = render_tir(&db, file);

    // hir_ty's dump renders the call as written (no synthetic turbofish).
    assert!(
        output.contains("produce() : user.A"),
        "mixed OR should preserve the informative class branch as a partial expected type for generic return inference, got:\n{output}"
    );
}

#[test]
fn projection_typed_field_access_reduces_through_the_class_argument() {
    // A field typed by a projection on the class's own bounded parameter
    // (`v T.Out` under `T extends HasOut`) reads back through a realized
    // instantiation as the projection's reduction, never the error
    // sentinel: the field's declaring interface comes from the class's
    // bounds, which every lowering of the field type must carry.
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
interface HasOut {
    type Out
}
class IntOut {
    implements HasOut {
        type Out = int
    }
}
class Proj<T extends HasOut> {
    v T.Out
}
function f() -> int {
    let p: Proj<IntOut> = Proj { v: 3 };
    p.v
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("p.v : int"),
        "the projection-typed field reads as `int`; got:\n{tir}"
    );
    assert!(
        !tir.contains("!error"),
        "no error sentinel in a clean program; got:\n{tir}"
    );
}

#[test]
fn typed_wildcard_match_exhaustiveness_narrowing_and_nested_patterns() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
interface Named {
    name: string,
}

class Dog {
    name: string,
    bark: int,
    implements Named {}
}

class Cat {
    name: string,
    lives: int,
    implements Named {}
}

class Box {
    value: int | string,
}

function union_exhaustive_and_narrowed(v: int | string) -> int {
    match (v) {
        let _: int => v + 1,
        let _: string => v.length(),
    }
}

function class_union_exhaustive(p: Dog | Cat) -> int {
    match (p) {
        let _: Dog => p.bark,
        let _: Cat => p.lives,
    }
}

function interface_narrowing(x: Named | int) -> int {
    match (x) {
        let _: Named => x.name.length(),
        let _: int => x,
    }
}

function nested_typed_wildcards(xs: (int | string)[], b: Box, pair: (int | string, string)) -> int {
    let _: int[] = [];
    let a = match (xs) {
        [let _: int, ..] => 1,
        _ => 2,
    };
    let c = match (b) {
        Box { value: let _: string } => 3,
        _ => 4,
    };
    let d = match (pair) {
        (let _: int, let s: string) => s.length(),
        _ => 0,
    };
    let _: (int[] | null) | bool = [];
    a + c + d
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        !tir.contains("  !! ") && !tir.contains("!error"),
        "typed wildcard patterns should typecheck cleanly and exhaustively, got:\n{tir}"
    );
}

#[test]
fn typed_wildcard_non_exhaustive_and_does_not_bind_underscore() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function missing_bool(v: int | string | bool) -> int {
    match (v) {
        let _: int => 1,
        let _: string => 2,
    }
}

function unreachable_duplicate(v: int | string) -> int {
    match (v) {
        let _: int => 1,
        let _: int => 2,
        let _: string => 3,
    }
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("non-exhaustive match"),
        "missing bool branch must report non-exhaustive match, got:\n{tir}"
    );
    assert!(
        tir.contains("unreachable arm"),
        "duplicate `let _: int` arm must report unreachable arm, got:\n{tir}"
    );

    // Check initializer type mismatch on `let _: T = e` in isolation so another
    // function's error cannot satisfy the assertion.
    let mut db_mismatch = make_db();
    let f_mismatch = db_mismatch.file(
        "mismatch.baml",
        r#"
function stmt_type_mismatch() -> int {
    let _: int = "nope";
    0
}
"#,
    );
    let tir_mismatch = render_tir(&db_mismatch, f_mismatch);
    assert!(
        tir_mismatch.contains("  !! ") && tir_mismatch.contains("int"),
        "mismatched `let _: int = \"nope\"` must report an int type-mismatch diagnostic, got:\n{tir_mismatch}"
    );

    // Ensure `let _: int` does not introduce a binding named `_` into scope.
    let mut db2 = make_db();
    let f2 = db2.file(
        "no_bind.baml",
        r#"
function tries_to_use_wildcard(v: int | string) -> int {
    match (v) {
        let _: int => _ + 1,
        let _: string => 0,
    }
}
"#,
    );
    let errors = baml_parser::typed_parse_errors(&db2, f2);
    let tir2 = render_tir(&db2, f2);
    assert!(
        !errors.is_empty() || tir2.contains("  !! ") || tir2.contains("!error"),
        "`let _: int` must not introduce a usable `_` variable in scope, got:\n{tir2}"
    );
}

#[test]
fn global_set_variable_method_call_is_not_hijacked_by_set_alias() {
    let mut db = make_db();
    let file = db.file(
        "global_set.baml",
        r#"
const set: int[] = [1, 2];

function main() -> int {
    set.length()
}
"#,
    );
    let parse_errors = baml_parser::typed_parse_errors(&db, file);
    let ast = baml_compiler2_hir::file_ast(&db, file);
    let idx = baml_compiler2_hir::file_semantic_index(&db, file);
    assert!(
        parse_errors.is_empty() && ast.diagnostics.is_empty() && idx.diagnostics().is_empty(),
        "global `const set: int[]` should have zero parse/AST/HIR diagnostics, got: {:?} {:?} {:?}",
        parse_errors,
        ast.diagnostics,
        idx.diagnostics()
    );
    let tir = render_tir(&db, file);
    assert!(
        !tir.contains("  !! ") && !tir.contains("!error"),
        "top-level `const set: int[] = [1, 2]; set.length()` should resolve to Array.length, got:\n{tir}"
    );

    // Static constructors on the `set` alias still work when a global is named `set`.
    let mut db2 = make_db();
    let f2 = db2.file(
        "global_set_ctor.baml",
        r#"
const set: set<int> = set.from([1, 2]);

function main() -> int {
    set.length()
}
"#,
    );
    let parse_errors2 = baml_parser::typed_parse_errors(&db2, f2);
    let ast2 = baml_compiler2_hir::file_ast(&db2, f2);
    let idx2 = baml_compiler2_hir::file_semantic_index(&db2, f2);
    assert!(
        parse_errors2.is_empty() && ast2.diagnostics.is_empty() && idx2.diagnostics().is_empty(),
        "global `const set: set<int> = set.from([1, 2])` should have zero parse/AST/HIR diagnostics, got: {:?} {:?} {:?}",
        parse_errors2,
        ast2.diagnostics,
        idx2.diagnostics()
    );
    let mut checked_lets = 0usize;
    for &scope_id in &idx2.scope_ids {
        let Some(owner @ baml_compiler2_hir::body::BodyOwnerId::Let(_)) =
            baml_compiler2_hir_ty::ide::owner_for_scope(&db2, scope_id)
        else {
            continue;
        };
        checked_lets += 1;
        let let_inf = baml_compiler2_hir_ty::infer::infer_body(&db2, owner);
        assert!(
            let_inf.diagnostics.is_empty(),
            "global `const set: set<int> = set.from([1, 2])` initializer should typecheck with zero diagnostics, got: {:?}",
            let_inf.diagnostics
        );
    }
    assert!(
        checked_lets >= 1,
        "expected at least one top-level `const set` binding scope"
    );
    let tir2 = render_tir(&db2, f2);
    assert!(
        !tir2.contains("  !! ") && !tir2.contains("!error"),
        "top-level `const set: set<int> = set.from([1, 2]); set.length()` should typecheck cleanly, got:\n{tir2}"
    );
}

#[test]
fn captured_local_is_not_narrowed_by_typed_wildcard_match() {
    // A local captured by a closure/task could be mutated concurrently, so
    // `let _: int => ...` must NOT narrow `v` (it requires an explicit rebind).
    let mut db = make_db();
    let f = db.file(
        "captured_wildcard_narrow.baml",
        r#"
function classify(v: int | string) -> string {
    let mutate = () -> { v = 10; };
    mutate();
    match (v) {
        let _: int => `int:${v + 1}`,
        let _: string => `str:${v.length()}`,
    }
}
"#,
    );
    let tir = render_tir(&db, f);
    assert!(
        tir.contains("  !! "),
        "captured local `v` must not narrow under `let _: T` match arm, got:\n{tir}"
    );

    // Explicit rebinding on the same captured `v` is sound and compiles cleanly.
    let mut db2 = make_db();
    let f2 = db2.file(
        "captured_rebind_match.baml",
        r#"
function classify(v: int | string) -> string {
    let mutate = () -> { v = 10; };
    mutate();
    match (v) {
        let n: int => `int:${n + 1}`,
        let s: string => `str:${s.length()}`,
    }
}
"#,
    );
    let tir2 = render_tir(&db2, f2);
    assert!(
        !tir2.contains("  !! ") && !tir2.contains("!error"),
        "explicit rebind on captured `v` should typecheck cleanly, got:\n{tir2}"
    );
}
