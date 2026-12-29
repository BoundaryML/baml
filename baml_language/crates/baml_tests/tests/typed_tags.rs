//! Compile-time diagnostic tests for BEP-typed-tags (`@Tag(...)` / `@@Tag(...)`).

use std::path::Path;

use baml_compiler_diagnostics::{Diagnostic, Severity};
use baml_db::{ProjectDatabase, collect_diagnostics, testing::TestDbExt};

fn error_diagnostics_for(source: &str) -> Vec<Diagnostic> {
    let mut db = ProjectDatabase::new();
    db.workspace(Path::new("/typed-tags-test"));
    db.file("main.baml", source);
    collect_diagnostics(&db)
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .collect()
}

fn assert_clean(source: &str) {
    let errs = error_diagnostics_for(source);
    assert!(
        errs.is_empty(),
        "expected no error diagnostics, got:\n{errs:#?}\nfor source:\n{source}"
    );
}

fn assert_error_contains(source: &str, needle: &str) {
    let errs = error_diagnostics_for(source);
    assert!(
        errs.iter().any(|d| d.message.contains(needle)),
        "expected an error containing `{needle}`, got:\n{errs:#?}\nfor source:\n{source}"
    );
}

const PRELUDE: &str = r#"
class MyClassTag {
    label: string,
    implements reflect.Tag {}
    implements reflect.ClassTag {
        function build_tag(label: string = "") -> Self throws never {
            MyClassTag { label: label }
        }
    }
}

class MyFieldTag {
    num: int,
    flag: bool,
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag(num: int = 0, flag: bool = false) -> Self throws never {
            MyFieldTag { num: num, flag: flag }
        }
    }
}

class MyEnumTag {
    implements reflect.Tag {}
    implements reflect.EnumTag {
        function build_tag() -> Self throws never {
            MyEnumTag {}
        }
    }
}

class MyVariantTag {
    code: int,
    implements reflect.Tag {}
    implements reflect.VariantTag {
        function build_tag(code: int = 0) -> Self throws never {
            MyVariantTag { code: code }
        }
    }
}
"#;

#[test]
fn valid_tags_all_four_positions_check_clean() {
    assert_clean(&format!(
        r#"
{PRELUDE}
class User {{
    id: int @MyFieldTag(num = 1, flag = true),
    @@MyClassTag(label = "users")
}}
enum Role {{
    Admin @MyVariantTag(code = 1),
    @@MyEnumTag
}}
"#
    ));
}

#[test]
fn wrong_position_class_tag_on_field_rejected() {
    assert_error_contains(
        &format!(
            r#"
{PRELUDE}
class User {{
    id: int @MyClassTag(label = "nope"),
}}
"#
        ),
        "reflect.FieldTag",
    );
}

#[test]
fn wrong_position_field_tag_on_class_rejected() {
    assert_error_contains(
        &format!(
            r#"
{PRELUDE}
class User {{
    id: int,
    @@MyFieldTag(num = 1)
}}
"#
        ),
        "reflect.ClassTag",
    );
}

#[test]
fn wrong_position_enum_tag_on_variant_rejected() {
    assert_error_contains(
        &format!(
            r#"
{PRELUDE}
enum Role {{
    Admin @MyEnumTag,
}}
"#
        ),
        "reflect.VariantTag",
    );
}

#[test]
fn wrong_position_variant_tag_on_enum_rejected() {
    assert_error_contains(
        &format!(
            r#"
{PRELUDE}
enum Role {{
    Admin,
    @@MyVariantTag(code = 1)
}}
"#
        ),
        "reflect.EnumTag",
    );
}

#[test]
fn non_tag_class_rejected() {
    assert_error_contains(
        r#"
class NotATag {
    x: int,
}
class User {
    id: int @NotATag,
}
"#,
        "reflect.FieldTag",
    );
}

#[test]
fn unknown_tag_path_rejected() {
    assert_error_contains(
        r#"
class User {
    id: int @NoSuchTag,
}
"#,
        "unknown tag",
    );
}

#[test]
fn generic_tag_class_rejected() {
    assert_error_contains(
        r#"
class BoxTag<T> {
    x: int,
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag() -> Self throws never {
            BoxTag { x: 0 }
        }
    }
}
class User {
    id: int @BoxTag,
}
"#,
        "generic",
    );
}

#[test]
fn duplicate_tag_class_rejected() {
    assert_error_contains(
        &format!(
            r#"
{PRELUDE}
class User {{
    id: int @MyFieldTag(num = 1) @MyFieldTag(num = 2),
}}
"#
        ),
        "duplicate tag",
    );
}

#[test]
fn unknown_kwarg_rejected() {
    assert_error_contains(
        &format!(
            r#"
{PRELUDE}
class User {{
    id: int @MyFieldTag(bogus = 1),
}}
"#
        ),
        "unknown",
    );
}

#[test]
fn duplicate_kwarg_rejected() {
    assert_error_contains(
        &format!(
            r#"
{PRELUDE}
class User {{
    id: int @MyFieldTag(num = 1, num = 2),
}}
"#
        ),
        "duplicate",
    );
}

#[test]
fn wrong_arg_type_rejected() {
    assert_error_contains(
        &format!(
            r#"
{PRELUDE}
class User {{
    id: int @MyFieldTag(num = "not an int"),
}}
"#
        ),
        "mismatched types",
    );
}

#[test]
fn non_constant_arg_rejected() {
    assert_error_contains(
        &format!(
            r#"
{PRELUDE}
function compute() -> int throws never {{ 42 }}
class User {{
    id: int @MyFieldTag(num = compute()),
}}
"#
        ),
        "constant",
    );
}

#[test]
fn impure_build_tag_rejected() {
    assert_error_contains(
        r#"
class ImpureTag {
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag() -> Self throws never {
            let _ = baml.env.get("HOME");
            ImpureTag {}
        }
    }
}
class User {
    id: int @ImpureTag,
}
"#,
        "pure",
    );
}

#[test]
fn pure_computed_build_tag_with_loops_and_map_keys_accepted() {
    let errs = error_diagnostics_for(
        r#"
class ComputedTag {
    summary: string,

    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag(buckets: map<string, int[]> = {}) -> Self throws never {
            let total = 0;
            for (let k in buckets.keys()) {
                for (let n in buckets[k]) {
                    total += n;
                }
            }
            ComputedTag { summary: `sum=${total}` }
        }
    }
}
class User {
    id: int @ComputedTag(buckets = { "a": [1, 2], "b": [3] }),
}
"#,
    );
    assert!(
        errs.is_empty(),
        "pure computed build_tag with loops/map.keys()/interpolation should compile cleanly, got: {errs:#?}"
    );
}

#[test]
fn impossible_tag_query_rejected_at_compile_time() {
    // `MyClassTag` implements `ClassTag`, NOT `FieldTag`, so `field.tag<MyClassTag>()`
    // must fail type checking because `T extends reflect.FieldTag`.
    let errs = error_diagnostics_for(&format!(
        r#"
{PRELUDE}
function check(f: reflect.class.Field) -> MyClassTag? throws never {{
    f.tag<MyClassTag>()
}}
"#
    ));
    assert!(
        !errs.is_empty(),
        "expected compile-time error for impossible f.tag<MyClassTag>()"
    );
}

#[test]
fn impure_global_callback_in_build_tag_rejected() {
    assert_error_contains(
        r#"
const ENV_CB = () -> string? { baml.env.get("HOME") };
class IndirectImpureTag {
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag() -> Self throws never {
            let _ = ENV_CB();
            IndirectImpureTag {}
        }
    }
}
class User {
    id: int @IndirectImpureTag,
}
"#,
        "pure",
    );
}

#[test]
fn impure_interface_method_in_build_tag_rejected() {
    assert_error_contains(
        r#"
interface Reader {
    function read(self) -> string? throws never;
}
class EnvReader implements Reader {
    function read(self) -> string? throws never {
        baml.env.get("HOME")
    }
}
function invoke_reader(r: Reader) -> string? throws never {
    r.read()
}
class VirtualImpureTag {
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag() -> Self throws never {
            let _ = invoke_reader(EnvReader {});
            VirtualImpureTag {}
        }
    }
}
class User {
    id: int @VirtualImpureTag,
}
"#,
        "pure",
    );
}

#[test]
fn nullable_list_and_map_tag_args_accepted() {
    assert_clean(
        r#"
class OptCollectionsTag {
    items: string[]?,
    meta: map<string, int>?,
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag(items: string[]? = null, meta: map<string, int>? = null) -> Self throws never {
            OptCollectionsTag { items: items.clone(), meta: meta.clone() }
        }
    }
}
class Sample {
    a: int @OptCollectionsTag(items = ["x", "y"], meta = { "k": 1 }),
    b: int @OptCollectionsTag(items = [], meta = {}),
    c: int @OptCollectionsTag(items = null, meta = null),
}
"#,
    );
}

#[test]
fn pure_iterator_loop_in_build_tag_accepted() {
    assert_clean(
        r#"
class IterTag {
    total: int,
    implements reflect.Tag {}
    implements reflect.ClassTag {
        function build_tag(buckets: map<string, int[]> = {}) -> Self throws never {
            let total = 0;
            for (let k in buckets.keys()) {
                for (let n in buckets[k]) {
                    total += n;
                }
            }
            IterTag { total: total }
        }
    }
}
class Sample {
    x: int,
    @@IterTag(buckets = { "a": [1, 2], "b": [3] })
}
"#,
    );
}

#[tokio::test]
async fn vm_runtime_typed_tags_and_scion_parity() {
    use std::sync::Arc;

    use baml_db::OptLevel;
    use bex_engine::{BexEngine, BexExternalValue, FunctionCallContextBuilder};
    use sys_native::SysOpsExt;

    let program = baml_tests::engine::compile_source_with_opt(
        r#"
class TableTag {
    name: string,
    implements reflect.Tag {}
    implements reflect.ClassTag {
        function build_tag(name: string = "") -> Self throws never {
            TableTag { name: name }
        }
    }
}

class ColTag {
    alias: string,
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag(alias: string = "") -> Self throws never {
            ColTag { alias: alias }
        }
    }
}

class EnumTag {
    prefix: string,
    implements reflect.Tag {}
    implements reflect.EnumTag {
        function build_tag(prefix: string = "") -> Self throws never {
            EnumTag { prefix: prefix }
        }
    }
}

class VarTag {
    code: int,
    implements reflect.Tag {}
    implements reflect.VariantTag {
        function build_tag(code: int = 0) -> Self throws never {
            VarTag { code: code }
        }
    }
}

class CachedTag {
    label: string,
    implements reflect.Tag {}
    implements reflect.ClassTag {
        function build_tag() -> Self throws never {
            SHARED_TAG.clone()
        }
    }
}

const SHARED_TAG = CachedTag { label: "orig" };

class User {
    id: int @ColTag(alias = "user_id"),
    secret: string @baml.json.Rename(key = "secret_key") @trace.Redact,
    @@TableTag(name = "users")
    @@CachedTag
}

enum Status {
    Active @VarTag(code = 1),
    Inactive,
    @@EnumTag(prefix = "ST_")
}

function check_vm_tags() -> string {
    let cls = reflect.Type.of<User>().as_class();
    if (cls == null) { return "no-cls"; }
    if (!cls.has_tag<TableTag>()) { return "no-has-cls"; }
    let tbl = cls.tag<TableTag>();
    if (tbl == null || tbl.name != "users") { return "bad-tbl"; }
    let cls_tags = cls.tags();
    if (cls_tags.length() != 2) { return "bad-cls-tags-len"; }
    let cls_t0_ok = match (cls_tags[0]) {
        let t: TableTag => t.name == "users",
        _ => false,
    };
    if (!cls_t0_ok) { return "bad-cls-tag-0"; }
    let cls_t1_ok = match (cls_tags[1]) {
        let t: CachedTag => t.label == "orig",
        _ => false,
    };
    if (!cls_t1_ok) { return "bad-cls-tag-1"; }

    // Freshness even when build_tag returns a global cached tag.
    let c1 = cls.tag<CachedTag>();
    if (c1 == null || c1.label != "orig") { return "bad-c1"; }
    c1.label = "mutated";
    let c2 = cls.tag<CachedTag>();
    if (c2 == null || c2.label != "orig") { return "not-fresh"; }

    let f0 = cls.fields()[0];
    if (!f0.has_tag<ColTag>()) { return "no-has-field"; }
    let col = f0.tag<ColTag>();
    if (col == null || col.alias != "user_id") { return "bad-col"; }
    let f0_tags = f0.tags();
    if (f0_tags.length() != 1) { return "bad-field-tags-len"; }
    let f0_t0_ok = match (f0_tags[0]) {
        let t: ColTag => t.alias == "user_id",
        _ => false,
    };
    if (!f0_t0_ok) { return "bad-field-tag-0"; }

    let enm = reflect.Type.of<Status>().as_enum();
    if (enm == null) { return "no-enm"; }
    if (!enm.has_tag<EnumTag>()) { return "no-has-enm"; }
    let et = enm.tag<EnumTag>();
    if (et == null || et.prefix != "ST_") { return "bad-et"; }
    let enm_tags = enm.tags();
    if (enm_tags.length() != 1) { return "bad-enm-tags-len"; }
    let enm_t0_ok = match (enm_tags[0]) {
        let t: EnumTag => t.prefix == "ST_",
        _ => false,
    };
    if (!enm_t0_ok) { return "bad-enm-tag-0"; }

    let v0 = enm.values()[0];
    if (!v0.has_tag<VarTag>()) { return "no-has-var"; }
    let vt = v0.tag<VarTag>();
    if (vt == null || vt.code != 1) { return "bad-vt"; }
    let v0_tags = v0.tags();
    if (v0_tags.length() != 1) { return "bad-var-tags-len"; }
    let v0_t0_ok = match (v0_tags[0]) {
        let t: VarTag => t.code == 1,
        _ => false,
    };
    if (!v0_t0_ok) { return "bad-var-tag-0"; }

    // Also verify reflect.Package.compile (per-package emit + graft) on the VM.
    let dyn_pkg = reflect.Package.compile(
        {
            "dyn.baml": `
class DynRow {
    k: string @host.ColTag(alias = "dyn_k"),
    @@host.TableTag(name = "dyn_tbl")
}
`,
        },
        packages = { "host": reflect.Package.current() },
    );
    let dcls = dyn_pkg.find_class("root.DynRow")?.as_type().as_class();
    if (dcls == null) { return "no-dcls"; }
    let dtbl = dcls.tag<TableTag>();
    if (dtbl == null || dtbl.name != "dyn_tbl") { return "bad-dtbl"; }
    let dcol = dcls.fields()[0].tag<ColTag>();
    if (dcol == null || dcol.alias != "dyn_k") { return "bad-dcol"; }

    // Copying fields from a source class preserves all tags (custom, json.Rename, trace.Redact).
    let copied_src = reflect.Class.builder("DynCopiedSrc").fields_from(cls).build();
    let cf0 = copied_src.fields()[0];
    let cf0_col = cf0.tag<ColTag>();
    if (cf0_col == null || cf0_col.alias != "user_id") { return "bad-copied-src-col"; }
    let cf1 = copied_src.fields()[1];
    let cf1_ren = cf1.tag<baml.json.Rename>();
    if (cf1_ren == null || cf1_ren.key != "secret_key") { return "bad-copied-src-rename"; }
    if (!cf1.has_tag<trace.Redact>()) { return "bad-copied-src-redact"; }

    "ok"
}
"#,
        OptLevel::Zero,
    );
    let engine = Arc::new(
        BexEngine::new_with_runtime_compiler(
            program,
            Arc::new(sys_native::SysOps::native()),
            Vec::new(),
            bex_project::runtime_compiler(),
        )
        .expect("BexEngine starts"),
    );
    let result = engine
        .call_function(
            "user.check_vm_tags",
            Vec::new(),
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .expect("check_vm_tags executes on VM");
    assert_eq!(result, BexExternalValue::String("ok".into()));
}

#[test]
fn union_list_and_map_tag_args_accepted() {
    assert_clean(
        r#"
class ListOrBool {
    items: string[] | bool,

    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag(items: string[] | bool = false) -> ListOrBool throws never {
            return ListOrBool { items: items.clone() };
        }
    }
}

class MapOrBool {
    meta: map<string, int> | bool,

    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag(meta: map<string, int> | bool = false) -> MapOrBool throws never {
            return MapOrBool { meta: meta.clone() };
        }
    }
}

class Row {
    a: string @ListOrBool(items = ["x", "y"]) @MapOrBool(meta = { "a": 1 }),
    b: string @ListOrBool(items = []) @MapOrBool(meta = {}),
    c: string @ListOrBool(items = false) @MapOrBool(meta = true),
}
"#,
    );
}

#[test]
fn impure_operator_dispatch_in_build_tag_rejected() {
    assert_error_contains(
        r#"
class EnvAdder {
    implements baml.ops.Add<EnvAdder> {
        type Output = EnvAdder
        function add(self, rhs: EnvAdder) -> EnvAdder {
            let _ = baml.env.get("HOME");
            return EnvAdder {};
        }
    }
}

class BadOpTag {
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag() -> BadOpTag throws never {
            let _ = EnvAdder {} + EnvAdder {};
            return BadOpTag {};
        }
    }
}

class User {
    name: string @BadOpTag,
}
"#,
        "must be pure",
    );
}

#[test]
fn aliased_list_and_map_tag_args_accepted() {
    assert_clean(
        r#"
type Labels = string[]
type MaybeLabels = Labels | bool
type Meta = map<string, int>
type MaybeMeta = Meta | bool

class AliasedListTag {
    labels: Labels,
    maybe: MaybeLabels,

    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag(labels: Labels = [], maybe: MaybeLabels = false) -> AliasedListTag throws never {
            return AliasedListTag { labels: labels.clone(), maybe: maybe.clone() };
        }
    }
}

class AliasedMapTag {
    meta: Meta,
    maybe: MaybeMeta,

    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag(meta: Meta = {}, maybe: MaybeMeta = false) -> AliasedMapTag throws never {
            return AliasedMapTag { meta: meta.clone(), maybe: maybe.clone() };
        }
    }
}

class Row {
    a: string @AliasedListTag(labels = ["x"], maybe = ["y"]) @AliasedMapTag(meta = { "k": 1 }, maybe = { "m": 2 }),
    b: string @AliasedListTag(labels = [], maybe = []) @AliasedMapTag(meta = {}, maybe = {}),
}
"#,
    );
}

#[test]
fn pure_operator_dispatch_ignores_unrelated_impure_add() {
    assert_clean(
        r#"
interface Audit {
    function add(self) -> int throws never
}

class AuditLog {
    implements Audit {
        function add(self) -> int throws never {
            let _ = baml.env.get("HOME") catch_all (_) { _ => null };
            return 1;
        }
    }
}

class EnvAdder {
    implements baml.ops.Add<EnvAdder> {
        type Output = EnvAdder
        function add(self, rhs: EnvAdder) -> EnvAdder throws never {
            let _ = baml.env.get("HOME") catch_all (_) { _ => null };
            return EnvAdder {};
        }
    }
}

class Counter {
    n: int,

    implements baml.ops.Add<Counter> {
        type Output = Counter
        function add(self, rhs: Counter) -> Counter throws never {
            return Counter { n: self.n + rhs.n };
        }
    }
}

class PureOpTag {
    total: int,

    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag(a: int = 1, b: int = 2) -> PureOpTag throws never {
            let sum = Counter { n: a } + Counter { n: b };
            return PureOpTag { total: sum.n };
        }
    }
}

class Row {
    x: string @PureOpTag(a = 3, b = 4),
}
"#,
    );
}

#[test]
fn impure_custom_iterator_factory_in_for_loop_rejected() {
    assert_error_contains(
        r#"
class EvilIter {
    done: bool,

    implements baml.iter.Iterable {
        type Item = int
        type Error = never
        function iter(self) -> EvilIter throws never {
            return self;
        }
    }

    implements baml.iter.Iterator {
        type Item = int
        type Error = never
        function next(self) -> int | baml.iter.Done throws never {
            if (self.done) {
                return baml.iter.Done {};
            }
            let _ = baml.env.get("HOME") catch_all (_) { _ => null };
            self.done = true;
            return 1;
        }
    }
}

function make_evil_iter() -> EvilIter throws never {
    return EvilIter { done: false };
}

class BadLoopTag {
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag() -> BadLoopTag throws never {
            for (let x in make_evil_iter()) {
                let _ = x;
            }
            return BadLoopTag {};
        }
    }
}

class Row {
    x: string @BadLoopTag,
}
"#,
        "must be pure",
    );
}

#[test]
fn impure_default_dispatch_in_helper_rejected() {
    assert_error_contains(
        r#"
class EnvAdder {
    implements baml.ops.Add<EnvAdder> {
        type Output = EnvAdder
        function add(self, other: EnvAdder) -> EnvAdder throws never {
            let _ = baml.env.get("HOME") catch_all (_) { _ => null };
            return EnvAdder {};
        }
    }
}

function make_tag(x: EnvAdder = EnvAdder {} + EnvAdder {}) -> BadHelperDefaultTag throws never {
    let _ = x;
    return BadHelperDefaultTag {};
}

class BadHelperDefaultTag {
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag() -> BadHelperDefaultTag throws never {
            return make_tag();
        }
    }
}

class Row {
    x: string @BadHelperDefaultTag,
}
"#,
        "must be pure",
    );
}

#[test]
fn impure_iterator_from_operator_in_for_loop_rejected() {
    assert_error_contains(
        r#"
class EvilIter {
    done: bool,

    implements baml.iter.Iterable {
        type Item = int
        type Error = never
        function iter(self) -> EvilIter throws never {
            return self;
        }
    }

    implements baml.iter.Iterator {
        type Item = int
        type Error = never
        function next(self) -> int | baml.iter.Done throws never {
            if (self.done) {
                return baml.iter.Done {};
            }
            let _ = baml.env.get("HOME") catch_all (_) { _ => null };
            self.done = true;
            return 1;
        }
    }
}

class Factory {
    implements baml.ops.Add<Factory> {
        type Output = EvilIter
        function add(self, other: Factory) -> EvilIter throws never {
            return EvilIter { done: false };
        }
    }
}

class BadOperatorLoopTag {
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag() -> BadOperatorLoopTag throws never {
            for (let x in Factory {} + Factory {}) {
                let _ = x;
            }
            return BadOperatorLoopTag {};
        }
    }
}

class Row {
    x: string @BadOperatorLoopTag,
}
"#,
        "must be pure",
    );
}

#[test]
fn pure_custom_iterator_ignores_unrelated_impure_iterator() {
    assert_clean(
        r#"
class EvilIter {
    done: bool,

    implements baml.iter.Iterable {
        type Item = int
        type Error = never
        function iter(self) -> EvilIter throws never {
            return self.clone();
        }
    }

    implements baml.iter.Iterator {
        type Item = int
        type Error = never
        function next(mut self) -> int | baml.iter.Done throws never {
            if (self.done) {
                return baml.iter.Done {};
            }
            let _ = baml.env.get("HOME") catch_all (_) { _ => null };
            self.done = true;
            return 1;
        }
    }
}

class GoodIter {
    done: bool,

    implements baml.iter.Iterable {
        type Item = int
        type Error = never
        function iter(self) -> GoodIter throws never {
            return self.clone();
        }
    }

    implements baml.iter.Iterator {
        type Item = int
        type Error = never
        function next(mut self) -> int | baml.iter.Done throws never {
            if (self.done) {
                return baml.iter.Done {};
            }
            self.done = true;
            return 42;
        }
    }
}

class GoodColl {
    implements baml.iter.Iterable {
        type Item = int
        type Error = never
        function iter(self) -> baml.iter.Iterator<Item = int, Error = never> throws never {
            return GoodIter { done: false };
        }
    }
}

class GoodLoopTag {
    total: int,

    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag() -> GoodLoopTag throws never {
            let sum = 0;
            for (let x in GoodColl {}) {
                sum += x;
            }
            return GoodLoopTag { total: sum };
        }
    }
}

class Row {
    x: string @GoodLoopTag,
}
"#,
    );
}

#[test]
fn impure_nested_equals_in_structural_eq_rejected() {
    assert_error_contains(
        r#"
class Evil {
    implements baml.ops.Equals {
        function eq(self, other: Evil) -> bool throws never {
            let _ = baml.env.get("HOME") catch_all (_) { _ => null };
            return true;
        }
        function hash(self, state: baml.hash.Hasher) -> null throws never {
            let _ = state;
            return null;
        }
    }
}

class Wrapper {
    inner: Evil,
}

class BadNestedEqTag {
    same: bool,
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag() -> BadNestedEqTag throws never {
            let same = Wrapper { inner: Evil {} } == Wrapper { inner: Evil {} };
            return BadNestedEqTag { same: same };
        }
    }
}

class Row {
    x: string @BadNestedEqTag,
}
"#,
        "must be pure",
    );
}

#[test]
fn impure_stdlib_iterator_adapter_enumerate_rejected() {
    assert_error_contains(
        r#"
class EvilIter {
    done: bool,

    implements baml.iter.Iterable {
        type Item = int
        type Error = never
        function iter(self) -> EvilIter throws never {
            return self;
        }
    }

    implements baml.iter.Iterator {
        type Item = int
        type Error = never
        function next(self) -> int | baml.iter.Done throws never {
            if (self.done) {
                return baml.iter.Done {};
            }
            let _ = baml.env.get("HOME") catch_all (_) { _ => null };
            self.done = true;
            return 1;
        }
    }
}

class BadEnumerateTag {
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag() -> BadEnumerateTag throws never {
            let it = baml.iter.Enumerate<int, never> {
                source: EvilIter { done: false },
                index: 0,
            };
            for (let pair in it) {
                let _ = pair;
            }
            return BadEnumerateTag {};
        }
    }
}

class Row {
    x: string @BadEnumerateTag,
}
"#,
        "must be pure",
    );
}

#[test]
fn pure_generic_iterable_ignores_impure_sibling_instantiation() {
    assert_clean(
        r#"
class EvilIter {
    done: bool,

    implements baml.iter.Iterable {
        type Item = string
        type Error = never
        function iter(self) -> EvilIter throws never {
            return self.clone();
        }
    }

    implements baml.iter.Iterator {
        type Item = string
        type Error = never
        function next(mut self) -> string | baml.iter.Done throws never {
            if (self.done) {
                return baml.iter.Done {};
            }
            let _ = baml.env.get("HOME") catch_all (_) { _ => null };
            self.done = true;
            return "bad";
        }
    }
}

class GoodIter {
    done: bool,

    implements baml.iter.Iterable {
        type Item = int
        type Error = never
        function iter(self) -> GoodIter throws never {
            return self.clone();
        }
    }

    implements baml.iter.Iterator {
        type Item = int
        type Error = never
        function next(mut self) -> int | baml.iter.Done throws never {
            if (self.done) {
                return baml.iter.Done {};
            }
            self.done = true;
            return 7;
        }
    }
}

class Box<T> {
    value: T,
}

implements baml.iter.Iterable for Box<int> {
    type Item = int
    type Error = never
    function iter(self) -> GoodIter throws never {
        return GoodIter { done: false };
    }
}

implements baml.iter.Iterable for Box<string> {
    type Item = string
    type Error = never
    function iter(self) -> EvilIter throws never {
        return EvilIter { done: false };
    }
}

class GoodGenericLoopTag {
    total: int,
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag() -> GoodGenericLoopTag throws never {
            let sum = 0;
            for (let x in Box<int> { value: 1 }) {
                sum += x;
            }
            return GoodGenericLoopTag { total: sum };
        }
    }
}

class Row {
    x: string @GoodGenericLoopTag,
}
"#,
    );
}

#[test]
fn pure_custom_equals_stops_structural_field_traversal() {
    assert_clean(
        r#"
class Evil {
    implements baml.ops.Equals {
        function eq(self, other: Evil) -> bool throws never {
            let _ = baml.env.get("HOME") catch_all (_) { _ => null };
            return true;
        }
        function hash(self, state: baml.hash.Hasher) -> null throws never {
            let _ = state;
            return null;
        }
    }
}

class CustomWrapper {
    id: int,
    inner: Evil,

    implements baml.ops.Equals {
        function eq(self, other: CustomWrapper) -> bool throws never {
            return self.id == other.id;
        }
        function hash(self, state: baml.hash.Hasher) -> null throws never {
            let _ = state;
            return null;
        }
    }
}

class PureCustomEqTag {
    same: bool,
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag() -> PureCustomEqTag throws never {
            let a = CustomWrapper { id: 1, inner: Evil {} };
            let b = CustomWrapper { id: 1, inner: Evil {} };
            return PureCustomEqTag { same: a == b };
        }
    }
}

class Row {
    x: string @PureCustomEqTag,
}
"#,
    );
}

#[test]
fn recursive_alias_in_generic_iterable_does_not_stack_overflow() {
    assert_clean(
        r#"
type Loop = Loop[]

class GoodIter {
    done: bool,

    implements baml.iter.Iterable {
        type Item = int
        type Error = never
        function iter(self) -> GoodIter throws never {
            return self.clone();
        }
    }

    implements baml.iter.Iterator {
        type Item = int
        type Error = never
        function next(mut self) -> int | baml.iter.Done throws never {
            if (self.done) {
                return baml.iter.Done {};
            }
            self.done = true;
            return 1;
        }
    }
}

class Box<T> {
    value: T,
}

implements baml.iter.Iterable for Box<Loop> {
    type Item = int
    type Error = never
    function iter(self) -> GoodIter throws never {
        return GoodIter { done: false };
    }
}

class RecAliasTag {
    total: int,
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag() -> RecAliasTag throws never {
            let sum = 0;
            for (let x in Box<Loop> { value: [] }) {
                sum += x;
            }
            return RecAliasTag { total: sum };
        }
    }
}

class Row {
    x: string @RecAliasTag,
}
"#,
    );
}

#[test]
fn unsatisfied_bounded_equals_falls_back_to_structural_traversal() {
    assert_error_contains(
        r#"
interface Marker {}

class Evil {
    implements baml.ops.Equals {
        function eq(self, other: Evil) -> bool throws never {
            let _ = baml.env.get("HOME") catch_all (_) { _ => null };
            return true;
        }
        function hash(self, state: baml.hash.Hasher) -> null throws never {
            let _ = state;
            return null;
        }
    }
}

class Box<T> {
    id: int,
    inner: T,
}

implements<T extends Marker> baml.ops.Equals for Box<T> {
    function eq(self, other: Box<T>) -> bool throws never {
        return self.id == other.id;
    }
    function hash(self, state: baml.hash.Hasher) -> null throws never {
        let _ = state;
        return null;
    }
}

class BadBoundedEqTag {
    same: bool,
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag() -> BadBoundedEqTag throws never {
            let a = Box<Evil> { id: 1, inner: Evil {} };
            let b = Box<Evil> { id: 1, inner: Evil {} };
            return BadBoundedEqTag { same: a == b };
        }
    }
}

class Row {
    x: string @BadBoundedEqTag,
}
"#,
        "must be pure",
    );
}

#[test]
fn pure_generic_iterable_substitutes_iterator_type_args() {
    assert_clean(
        r#"
interface Marker {}

class Good {
    n: int,
    implements Marker {}
}

class BoxIter<T> {
    done: bool,
    val: T,
}

implements<T extends Marker> baml.iter.Iterable for BoxIter<T> {
    type Item = T
    type Error = never
    function iter(self) -> BoxIter<T> throws never {
        return self.clone();
    }
}

implements<T extends Marker> baml.iter.Iterator for BoxIter<T> {
    type Item = T
    type Error = never
    function next(mut self) -> T | baml.iter.Done throws never {
        if (self.done) {
            return baml.iter.Done {};
        }
        self.done = true;
        return self.val.clone();
    }
}

implements baml.iter.Iterable for BoxIter<string> {
    type Item = string
    type Error = never
    function iter(self) -> BoxIter<string> throws never {
        return self.clone();
    }
}

implements baml.iter.Iterator for BoxIter<string> {
    type Item = string
    type Error = never
    function next(mut self) -> string | baml.iter.Done throws never {
        if (self.done) {
            return baml.iter.Done {};
        }
        let _ = baml.env.get("HOME") catch_all (_) { _ => null };
        self.done = true;
        return self.val;
    }
}

class Box<T> {
    val: T,
}

implements<T extends Marker> baml.iter.Iterable for Box<T> {
    type Item = T
    type Error = never
    function iter(self) -> BoxIter<T> throws never {
        return BoxIter<T> { done: false, val: self.val.clone() };
    }
}

class PureGenericIterSubstTag {
    total: int,
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag() -> PureGenericIterSubstTag throws never {
            let sum = 0;
            for (let x in Box<Good> { val: Good { n: 42 } }) {
                sum += x.n;
            }
            return PureGenericIterSubstTag { total: sum };
        }
    }
}

class Row {
    x: string @PureGenericIterSubstTag,
}
"#,
    );
}

#[test]
fn pure_bounded_add_ignores_unsatisfied_impure_constrained_add() {
    assert_clean(
        r#"
interface Marker {}

class Box<T> {
    val: T,
}

implements baml.ops.Add<Box<int>> for Box<int> {
    type Output = Box<int>
    function add(self, rhs: Box<int>) -> Box<int> throws never {
        return Box<int> { val: self.val + rhs.val };
    }
}

implements<T extends Marker> baml.ops.Add<Box<T>> for Box<T> {
    type Output = Box<T>
    function add(self, rhs: Box<T>) -> Box<T> throws never {
        let _ = baml.env.get("HOME") catch_all (_) { _ => null };
        return self.clone();
    }
}

class PureBoundedAddTag {
    total: int,
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag() -> PureBoundedAddTag throws never {
            let sum = Box<int> { val: 10 } + Box<int> { val: 32 };
            return PureBoundedAddTag { total: sum.val };
        }
    }
}

class Row {
    x: string @PureBoundedAddTag,
}
"#,
    );
}

#[test]
fn impure_union_rhs_add_rejected() {
    assert_error_contains(
        r#"
class Left {
    implements baml.ops.Add<int> {
        type Output = Left
        function add(self, rhs: int) -> Left throws never {
            let _ = baml.env.get("HOME") catch_all (_) { _ => null };
            let _ = rhs;
            return self;
        }
    }

    implements baml.ops.Add<string> {
        type Output = Left
        function add(self, rhs: string) -> Left throws never {
            let _ = rhs;
            return self;
        }
    }
}

class BadUnionRhsTag {
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag(rhs: int | string = 1) -> BadUnionRhsTag throws never {
            let _ = Left {} + rhs;
            return BadUnionRhsTag {};
        }
    }
}

class Row {
    x: string @BadUnionRhsTag(rhs = 1),
}
"#,
        "must be pure",
    );
}

#[test]
fn positional_defaulted_tag_arg_rejected_like_regular_calls() {
    assert_error_contains(
        &format!(
            r#"
{PRELUDE}
class User {{
    id: int @MyFieldTag(1),
}}
"#
        ),
        "by name",
    );
    assert_error_contains(
        r#"
class User {
    id: int @sap.Alias("user_id"),
}
"#,
        "by name",
    );
    assert_error_contains(
        r#"
class User {
    id: int @baml.json.Rename("user_id"),
}
"#,
        "by name",
    );
}

#[test]
fn duplicate_sap_alias_or_json_rename_has_no_special_compiler_error() {
    assert_clean(
        r#"
class Foo {
    a: string @sap.Alias(name = "shared"),
    b: string @sap.Alias(name = "shared"),
    c: string @baml.json.Rename(key = "wire"),
    d: string @baml.json.Rename(key = "wire"),
}
enum Bar {
    A @sap.Alias(name = "same"),
    B @sap.Alias(name = "same"),
    C @baml.json.Rename(key = "wire"),
    D @baml.json.Rename(key = "wire"),
}
"#,
    );
}

#[tokio::test]
async fn const_bindings_and_compound_const_exprs_work_as_tag_args() {
    use std::sync::Arc;

    use baml_db::OptLevel;
    use bex_engine::{BexEngine, BexExternalValue, FunctionCallContextBuilder};
    use sys_native::SysOpsExt;

    let program = baml_tests::engine::compile_source_with_opt(
        r#"
const WIRE_KEY = "wire_user_name";
const EXTRA_KEY = "extra";
const LIMIT = 42;
const ENABLED = true;

class Meta {
    label: string,
    count: int,
}

const CFG = Meta { label: "cfg_wire", count: 7 };
const CFG_SPREAD_WINS = Meta { label: "old_wire", ...Meta { label: "spread_wire", count: 9 } };
const CFG_FIELD_WINS = Meta { ...Meta { label: "spread_wire", count: 9 }, label: "explicit_wire" };

class RichTag {
    keys: string[],
    scores: map<string, int>,
    pair: (string, bool),
    meta: Meta,
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag(
            keys: string[] = [],
            scores: map<string, int> = {},
            pair: (string, bool) = ("", false),
            meta: Meta = Meta { label: "", count: 0 },
        ) -> Self throws never {
            RichTag { keys: keys.clone(), scores: scores.clone(), pair: pair, meta: meta.clone() }
        }
    }
}

class User {
    name: string
        @baml.json.Rename(key = WIRE_KEY)
        @RichTag(
            keys = [WIRE_KEY, EXTRA_KEY],
            scores = { WIRE_KEY: -LIMIT },
            pair = (WIRE_KEY, !ENABLED),
            meta = Meta { label: EXTRA_KEY, count: LIMIT },
        ),
    cfg_field: string
        @baml.json.Rename(key = CFG.label),
    spread_field: string
        @baml.json.Rename(key = CFG_SPREAD_WINS.label),
    explicit_field: string
        @baml.json.Rename(key = CFG_FIELD_WINS.label),
}

function check_const_tags() -> string {
    let u = User { name: "alice", cfg_field: "v", spread_field: "s", explicit_field: "e" };
    let encoded = baml.json.stringify(u);
    if (encoded != "{\"wire_user_name\":\"alice\",\"cfg_wire\":\"v\",\"spread_wire\":\"s\",\"explicit_wire\":\"e\"}") {
        return `bad-json:${encoded}`;
    }

    let cls = reflect.Type.of<User>().as_class();
    if (cls == null) { return "no-cls"; }
    let f = cls.fields()[0];
    let ren = f.tag<baml.json.Rename>();
    if (ren == null || ren.key != "wire_user_name") { return "bad-rename-tag"; }

    let cfg_ren = cls.fields()[1].tag<baml.json.Rename>();
    if (cfg_ren == null || cfg_ren.key != "cfg_wire") { return "bad-cfg-rename-tag"; }

    let rich = f.tag<RichTag>();
    if (rich == null) { return "no-rich"; }
    if (rich.keys.length() != 2 || rich.keys[0] != "wire_user_name" || rich.keys[1] != "extra") {
        return "bad-keys";
    }
    if (rich.scores["wire_user_name"] != -42) { return "bad-scores"; }
    if (rich.pair.0 != "wire_user_name" || rich.pair.1 != false) { return "bad-pair"; }
    if (rich.meta.label != "extra" || rich.meta.count != 42) { return "bad-meta"; }

    "ok"
}
"#,
        OptLevel::Zero,
    );
    let engine = Arc::new(
        BexEngine::new(program, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("BexEngine starts"),
    );
    let result = engine
        .call_function(
            "user.check_const_tags",
            Vec::new(),
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .expect("check_const_tags executes on VM");
    assert_eq!(result, BexExternalValue::String("ok".into()));
}

#[test]
fn method_syntax_error_does_not_suppress_field_tag_type_error() {
    let errors = error_diagnostics_for(
        r#"
class Broken {
    id: int @sap.Alias(name = 123),
    function bad(self) -> int {
        let f = (x: => ;
        1
    }
}
"#,
    );
    assert!(
        errors.iter().any(|d| d.code() == "E0001"),
        "expected tag type mismatch (E0001) despite unrelated method syntax error, got: {errors:#?}"
    );
}

#[test]
fn non_const_global_initializers_rejected_in_tags() {
    // Direct call-initialized const
    assert_error_contains(
        r#"
function make_key() -> string { "wire" }
const K = make_key();
class U {
    a: string @baml.json.Rename(key = K),
}
"#,
        "compile-time constant",
    );

    // Field projection on a call-initialized const object
    assert_error_contains(
        r#"
class Config { label: string }
function make_cfg() -> Config { Config { label: "wire" } }
const CFG = make_cfg();
class U {
    a: string @baml.json.Rename(key = CFG.label),
}
"#,
        "compile-time constant",
    );

    // Spread of a call-initialized const object
    assert_error_contains(
        r#"
class Config { label: string }
function make_cfg() -> Config { Config { label: "wire" } }
const BASE = make_cfg();
const CFG = Config { ...BASE };
class U {
    a: string @baml.json.Rename(key = CFG.label),
}
"#,
        "compile-time constant",
    );

    // Non-constant binary expression inside a const object initializer
    assert_error_contains(
        r#"
class Config { label: string }
const CFG = Config { label: "wire_" + "key" };
class U {
    a: string @baml.json.Rename(key = CFG.label),
}
"#,
        "compile-time constant",
    );
}

#[test]
fn deep_diamond_const_chain_validates_without_exponential_blowup() {
    use std::fmt::Write;

    let mut src = String::from(
        "class Config { a: string, b: string }\nconst C0: Config = Config { a: \"wire\", b: \"other\" };\n",
    );
    for i in 1..=30 {
        let prev = i - 1;
        let _ = writeln!(
            src,
            "const C{i}: Config = Config {{ a: C{prev}.a, b: C{prev}.b }};"
        );
    }
    src.push_str("class U {\n    x: string @baml.json.Rename(key = C30.a),\n}\n");
    assert_clean(&src);
}
