use std::collections::BTreeMap;

use baml_base::Literal as LiteralValue;
use baml_compiler2_hir::loc::FunctionLoc;
use baml_compiler2_hir_ty::{layout, package_interface::PackageInterface};
use baml_db::{Name, ProjectDatabase};
use baml_type::{FunctionParamMode, Ty};
use serde::Serialize;

const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParamSchema {
    pub name: String,
    pub has_default: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_expression: Option<String>,
    pub schema: FieldSchema,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldSchemaField {
    pub name: String,
    pub schema: FieldSchema,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TypeSchema {
    Class { fields: Vec<FieldSchemaField> },
    Enum { values: Vec<String> },
    Alias { schema: FieldSchema },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum FieldSchema {
    String,
    Int,
    Float,
    Bool,
    Null,
    Bigint,
    Media {
        kind: String,
    },
    Literal {
        value: serde_json::Value,
    },
    Ref {
        name: String,
    },
    EnumVariant {
        name: String,
        value: String,
    },
    List {
        item: Box<FieldSchema>,
    },
    Map {
        key: Box<FieldSchema>,
        value: Box<FieldSchema>,
    },
    Tuple {
        elements: Vec<FieldSchema>,
    },
    Optional {
        inner: Box<FieldSchema>,
    },
    Union {
        variants: Vec<FieldSchema>,
    },
    Unsupported {
        display: String,
    },
}

pub(crate) fn function_param_schemas(
    db: &ProjectDatabase,
    function: FunctionLoc<'_>,
    iface: &PackageInterface,
    namespace_path: &[Name],
    name: &Name,
    is_llm: bool,
    table: &mut BTreeMap<String, TypeSchema>,
) -> Option<Vec<ParamSchema>> {
    let func = iface.lookup_function(namespace_path, name)?;
    let mut params = func.params.as_slice();
    if is_llm {
        while let Some((last, rest)) = params.split_last() {
            let is_injected = last
                .name
                .as_ref()
                .is_some_and(|n| baml_compiler2_ast::is_injected_llm_param(n));
            if is_injected {
                params = rest;
            } else {
                break;
            }
        }
    }
    let mut cx = SchemaCx {
        db,
        user_root: baml_compiler2_hir::file_package::file_package(db, function.file(db)).root,
        table,
    };
    let parameter_defaults =
        baml_compiler2_hir::signature::function_parameter_defaults(db, function);
    let source = function.file(db).text(db);
    let params = params
        .iter()
        .enumerate()
        .map(|(i, param)| ParamSchema {
            name: param
                .name
                .as_ref()
                .map_or_else(|| format!("arg{i}"), ToString::to_string),
            has_default: matches!(param.mode, FunctionParamMode::Optional),
            default_expression: parameter_defaults.param_default(i).map(|default_ref| {
                let range = parameter_defaults
                    .defaults
                    .source_map
                    .expr_span(default_ref.expr.expr());
                source[usize::from(range.start())..usize::from(range.end())].to_owned()
            }),
            schema: cx.field_schema(&param.ty, 0),
        })
        .collect();
    Some(params)
}

struct SchemaCx<'db, 't> {
    db: &'db ProjectDatabase,
    user_root: baml_base::SourceRoot,
    table: &'t mut BTreeMap<String, TypeSchema>,
}

impl SchemaCx<'_, '_> {
    fn key(&self, qtn: &baml_type::DeclName) -> String {
        crate::render::canonical_path(self.db, qtn)
    }

    fn unsupported(&self, ty: &Ty) -> FieldSchema {
        FieldSchema::Unsupported {
            display: ty.render_with(&baml_compiler2_hir_ty::render::Viewpoint::user_facing(
                self.db,
                self.user_root,
            )),
        }
    }

    fn field_schema(&mut self, ty: &Ty, depth: usize) -> FieldSchema {
        if depth >= MAX_DEPTH {
            return self.unsupported(ty);
        }
        match ty {
            Ty::String => FieldSchema::String,
            Ty::Int => FieldSchema::Int,
            Ty::Float => FieldSchema::Float,
            Ty::Bool => FieldSchema::Bool,
            Ty::Null => FieldSchema::Null,
            Ty::Bigint => FieldSchema::Bigint,
            Ty::Literal(lit, _) => match literal_value(lit) {
                Some(value) => FieldSchema::Literal { value },
                None => self.unsupported(ty),
            },
            Ty::Enum(qtn) => match layout::enum_ref_of(self.db, qtn) {
                Some(enum_ref) => {
                    let name = self.key(qtn);
                    let values = layout::enum_variants(self.db, enum_ref)
                        .iter()
                        .map(ToString::to_string)
                        .collect();
                    self.table
                        .entry(name.clone())
                        .or_insert(TypeSchema::Enum { values });
                    FieldSchema::Ref { name }
                }
                None => self.unsupported(ty),
            },
            Ty::EnumVariant(qtn, variant) => match layout::enum_ref_of(self.db, qtn) {
                Some(_) => FieldSchema::EnumVariant {
                    name: self.key(qtn),
                    value: variant.to_string(),
                },
                None => self.unsupported(ty),
            },
            Ty::Class(qtn, _)
                if let Some(kind) = baml_type::compiler_aliases::media_class(
                    baml_compiler2_hir::package::lang_roots(self.db),
                    qtn,
                ) =>
            {
                FieldSchema::Media {
                    kind: kind.tag_str().to_string(),
                }
            }
            Ty::Class(qtn, args) => {
                if !args.is_empty() {
                    return self.unsupported(ty);
                }
                let name = self.key(qtn);
                if self.table.contains_key(&name) {
                    return FieldSchema::Ref { name };
                }
                match layout::class_ref_of(self.db, qtn) {
                    Some(class) if layout::class_generic_params(self.db, class).is_empty() => {
                        self.table
                            .insert(name.clone(), TypeSchema::Class { fields: Vec::new() });
                        let fields = layout::class_fields(self.db, class)
                            .iter()
                            .map(|(field_name, field_ty)| FieldSchemaField {
                                name: field_name.to_string(),
                                schema: self.field_schema(field_ty, depth + 1),
                            })
                            .collect();
                        self.table
                            .insert(name.clone(), TypeSchema::Class { fields });
                        FieldSchema::Ref { name }
                    }
                    _ => self.unsupported(ty),
                }
            }
            Ty::TypeAlias(qtn) => {
                let name = self.key(qtn);
                if self.table.contains_key(&name) {
                    return FieldSchema::Ref { name };
                }
                match layout::alias_ref_of(self.db, qtn) {
                    Some(alias) => {
                        self.table.insert(
                            name.clone(),
                            TypeSchema::Alias {
                                schema: FieldSchema::Null,
                            },
                        );
                        let resolved = layout::alias_value(self.db, alias);
                        let schema = self.field_schema(&resolved, depth + 1);
                        self.table
                            .insert(name.clone(), TypeSchema::Alias { schema });
                        FieldSchema::Ref { name }
                    }
                    None => self.unsupported(ty),
                }
            }
            Ty::List(item) => FieldSchema::List {
                item: Box::new(self.field_schema(item, depth + 1)),
            },
            Ty::Map { key, value, .. } => FieldSchema::Map {
                key: Box::new(self.field_schema(key, depth + 1)),
                value: Box::new(self.field_schema(value, depth + 1)),
            },
            Ty::Tuple(elements) => FieldSchema::Tuple {
                elements: elements
                    .iter()
                    .map(|element| self.field_schema(element, depth + 1))
                    .collect(),
            },
            Ty::Union(members) => {
                if ty.is_nullable_union() {
                    let stripped = ty.strip_null();
                    if stripped.is_nullable_union() {
                        FieldSchema::Null
                    } else {
                        FieldSchema::Optional {
                            inner: Box::new(self.field_schema(&stripped, depth + 1)),
                        }
                    }
                } else {
                    FieldSchema::Union {
                        variants: members
                            .iter()
                            .map(|member| self.field_schema(member, depth + 1))
                            .collect(),
                    }
                }
            }
            _ => self.unsupported(ty),
        }
    }
}

fn literal_value(lit: &LiteralValue) -> Option<serde_json::Value> {
    match lit {
        LiteralValue::Int(i) => Some(serde_json::Value::from(*i)),
        LiteralValue::Float(s) => s
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(serde_json::Value::Number),
        LiteralValue::String(s) => Some(serde_json::Value::String(s.clone())),
        LiteralValue::Bool(b) => Some(serde_json::Value::Bool(*b)),
        LiteralValue::Bigint(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use baml_db::ProjectDatabase;
    use serde_json::{Value, json};

    use crate::{
        symbols::{FunctionListing, list_functions_with_metadata},
        test_support::TestDbExt,
    };

    fn db_with(files: &[(&str, &str)]) -> (ProjectDatabase, baml_base::SourceRoot) {
        let mut db = ProjectDatabase::new();
        let package = db.workspace(std::path::Path::new("/tmp"));
        for (path, source) in files {
            let full = format!("/tmp/{path}");
            db.file(std::path::Path::new(&full), source);
        }
        (db, package)
    }

    fn params_json(listing: &FunctionListing, fn_name: &str) -> Value {
        let function = listing
            .functions
            .iter()
            .find(|f| f.name == fn_name)
            .unwrap_or_else(|| panic!("function {fn_name} not found"));
        serde_json::to_value(
            function
                .params
                .as_ref()
                .unwrap_or_else(|| panic!("no params extracted for {fn_name}")),
        )
        .unwrap()
    }

    fn types_json(listing: &FunctionListing) -> Value {
        serde_json::to_value(&listing.types).unwrap()
    }

    #[test]
    fn primitives_lists_and_nullable_unions() {
        let (db, package) = db_with(&[(
            "main.baml",
            r#"
            function prim(a: int, b: string, c: bool, d: float?, e: string[], f: map<string, float>) -> int { 1 }
            "#,
        )]);
        let listing = list_functions_with_metadata(&db, package);
        assert_eq!(
            params_json(&listing, "prim"),
            json!([
                { "name": "a", "hasDefault": false, "schema": { "type": "int" } },
                { "name": "b", "hasDefault": false, "schema": { "type": "string" } },
                { "name": "c", "hasDefault": false, "schema": { "type": "bool" } },
                { "name": "d", "hasDefault": false,
                  "schema": { "type": "optional", "inner": { "type": "float" } } },
                { "name": "e", "hasDefault": false,
                  "schema": { "type": "list", "item": { "type": "string" } } },
                { "name": "f", "hasDefault": false,
                  "schema": { "type": "map", "key": { "type": "string" },
                              "value": { "type": "float" } } },
            ])
        );
        assert_eq!(types_json(&listing), json!({}));
    }

    #[test]
    fn nullary_function_gets_empty_schema_not_none() {
        let (db, package) = db_with(&[("main.baml", "function zero() -> int { 1 }")]);
        let listing = list_functions_with_metadata(&db, package);
        assert_eq!(params_json(&listing, "zero"), json!([]));
    }

    #[test]
    fn enum_and_nested_class_become_table_refs() {
        let (db, package) = db_with(&[(
            "main.baml",
            r#"
            enum Color { Red Green Blue }
            class Nested { x int }
            class Person {
                name string
                age int?
                nested Nested
            }
            function f(p: Person, c: Color) -> int { 1 }
            "#,
        )]);
        let listing = list_functions_with_metadata(&db, package);
        assert_eq!(
            params_json(&listing, "f"),
            json!([
                { "name": "p", "hasDefault": false,
                  "schema": { "type": "ref", "name": "user.Person" } },
                { "name": "c", "hasDefault": false,
                  "schema": { "type": "ref", "name": "user.Color" } },
            ])
        );
        assert_eq!(
            types_json(&listing),
            json!({
                "user.Color": { "kind": "enum", "values": ["Red", "Green", "Blue"] },
                "user.Nested": { "kind": "class", "fields": [
                    { "name": "x", "schema": { "type": "int" } },
                ] },
                "user.Person": { "kind": "class", "fields": [
                    { "name": "name", "schema": { "type": "string" } },
                    { "name": "age",
                      "schema": { "type": "optional", "inner": { "type": "int" } } },
                    { "name": "nested", "schema": { "type": "ref", "name": "user.Nested" } },
                ] },
            })
        );
    }

    #[test]
    fn shared_class_gets_one_table_entry_across_functions() {
        let (db, package) = db_with(&[(
            "main.baml",
            r#"
            class Shared { x int }
            function a(s: Shared) -> int { 1 }
            function b(s: Shared, t: Shared) -> int { 1 }
            "#,
        )]);
        let listing = list_functions_with_metadata(&db, package);
        let expected_ref = json!({ "type": "ref", "name": "user.Shared" });
        assert_eq!(params_json(&listing, "a")[0]["schema"], expected_ref);
        assert_eq!(params_json(&listing, "b")[0]["schema"], expected_ref);
        assert_eq!(params_json(&listing, "b")[1]["schema"], expected_ref);
        assert_eq!(
            types_json(&listing),
            json!({ "user.Shared": { "kind": "class", "fields": [
                { "name": "x", "schema": { "type": "int" } },
            ] } })
        );
    }

    #[test]
    fn diamond_dag_payload_is_linear_in_types() {
        use std::fmt::Write;
        let mut src = String::new();
        for i in 0..12 {
            let next = i + 1;
            writeln!(src, "class C{i} {{ a C{next} b C{next} c C{next} }}").unwrap();
        }
        src.push_str("class C12 { x int }\nfunction f(p: C0) -> int { 1 }\n");
        let (db, package) = db_with(&[("main.baml", &src)]);
        let listing = list_functions_with_metadata(&db, package);
        let params_bytes = serde_json::to_string(&params_json(&listing, "f"))
            .unwrap()
            .len();
        let types_bytes = serde_json::to_string(&types_json(&listing)).unwrap().len();
        let total = params_bytes + types_bytes;
        assert!(total < 8 * 1024, "params+types serialized to {total} bytes");
        assert_eq!(
            params_json(&listing, "f")[0]["schema"],
            json!({ "type": "ref", "name": "user.C0" })
        );
    }

    #[test]
    fn namespaced_class_uses_canonical_dotted_fqn() {
        let (db, package) = db_with(&[
            (
                "shapes/shapes.baml",
                "class Box { w int }\nfunction make(b: Box) -> int { 1 }",
            ),
            (
                "main.baml",
                "function use_box(b: root.shapes.Box) -> int { 1 }",
            ),
        ]);
        let listing = list_functions_with_metadata(&db, package);
        let expected_ref = json!({ "type": "ref", "name": "user.shapes.Box" });
        assert_eq!(
            params_json(&listing, "shapes.make")[0]["schema"],
            expected_ref
        );
        assert_eq!(params_json(&listing, "use_box")[0]["schema"], expected_ref);
        assert_eq!(
            types_json(&listing)["user.shapes.Box"],
            json!({ "kind": "class", "fields": [
                { "name": "w", "schema": { "type": "int" } },
            ] })
        );
    }

    #[test]
    fn recursive_class_refers_to_itself_through_the_table() {
        let (db, package) = db_with(&[(
            "main.baml",
            r#"
            class Tree {
                value int
                children Tree[]
            }
            function walk(t: Tree) -> int { 1 }
            "#,
        )]);
        let listing = list_functions_with_metadata(&db, package);
        assert_eq!(
            params_json(&listing, "walk")[0]["schema"],
            json!({ "type": "ref", "name": "user.Tree" })
        );
        assert_eq!(
            types_json(&listing)["user.Tree"],
            json!({ "kind": "class", "fields": [
                { "name": "value", "schema": { "type": "int" } },
                { "name": "children", "schema": {
                    "type": "list", "item": { "type": "ref", "name": "user.Tree" },
                } },
            ] })
        );
    }

    #[test]
    fn recursive_alias_gets_a_table_entry() {
        let (db, package) = db_with(&[(
            "main.baml",
            r#"
            type JSON = string | JSON[]
            function g(j: JSON) -> int { 1 }
            "#,
        )]);
        let listing = list_functions_with_metadata(&db, package);
        assert_eq!(
            params_json(&listing, "g")[0]["schema"],
            json!({ "type": "ref", "name": "user.JSON" })
        );
        assert_eq!(
            types_json(&listing)["user.JSON"],
            json!({ "kind": "alias", "schema": { "type": "union", "variants": [
                { "type": "string" },
                { "type": "list", "item": { "type": "ref", "name": "user.JSON" } },
            ] } })
        );
    }

    #[test]
    fn non_recursive_alias_gets_a_table_entry_too() {
        let (db, package) = db_with(&[(
            "main.baml",
            "type Age = int\nfunction h(a: Age) -> int { 1 }",
        )]);
        let listing = list_functions_with_metadata(&db, package);
        assert_eq!(
            params_json(&listing, "h")[0]["schema"],
            json!({ "type": "ref", "name": "user.Age" })
        );
        assert_eq!(
            types_json(&listing),
            json!({ "user.Age": { "kind": "alias", "schema": { "type": "int" } } })
        );
    }

    #[test]
    fn alias_dag_payload_is_linear_in_types() {
        use std::fmt::Write;
        let mut src = String::from("type A0 = int\n");
        for i in 1..=14 {
            let prev = i - 1;
            writeln!(src, "type A{i} = A{prev}[] | map<string, A{prev}>").unwrap();
        }
        src.push_str("function f(a: A14) -> int { 1 }\n");
        let (db, package) = db_with(&[("main.baml", &src)]);
        let listing = list_functions_with_metadata(&db, package);
        let total = serde_json::to_string(&params_json(&listing, "f"))
            .unwrap()
            .len()
            + serde_json::to_string(&types_json(&listing)).unwrap().len();
        assert!(total < 8 * 1024, "params+types serialized to {total} bytes");
        assert_eq!(
            params_json(&listing, "f")[0]["schema"],
            json!({ "type": "ref", "name": "user.A14" })
        );
    }

    #[test]
    fn long_acyclic_class_chain_is_depth_bounded() {
        use std::fmt::Write;
        let mut src = String::new();
        for i in 0..100 {
            let next = i + 1;
            writeln!(src, "class C{i} {{ a C{next} }}").unwrap();
        }
        src.push_str("class C100 { x int }\nfunction f(p: C0) -> int { 1 }\n");
        let (db, package) = db_with(&[("main.baml", &src)]);
        let listing = list_functions_with_metadata(&db, package);
        assert_eq!(
            params_json(&listing, "f")[0]["schema"],
            json!({ "type": "ref", "name": "user.C0" })
        );
        assert!(
            listing.types.len() < 100,
            "expected the chain to be cut at MAX_DEPTH, got {} entries",
            listing.types.len()
        );
        let cut = serde_json::to_string(&types_json(&listing)).unwrap();
        assert!(
            cut.contains("\"unsupported\""),
            "expected an unsupported tail"
        );
    }

    #[test]
    fn pure_alias_cycle_degrades_to_mutual_refs() {
        let (db, package) = db_with(&[(
            "main.baml",
            "type A = B\ntype B = A\nfunction c(x: A) -> int { 1 }",
        )]);
        let listing = list_functions_with_metadata(&db, package);
        assert_eq!(
            params_json(&listing, "c")[0]["schema"],
            json!({ "type": "ref", "name": "user.A" })
        );
        assert_eq!(
            types_json(&listing),
            json!({
                "user.A": { "kind": "alias", "schema": { "type": "ref", "name": "user.B" } },
                "user.B": { "kind": "alias", "schema": { "type": "ref", "name": "user.A" } },
            })
        );
    }

    #[test]
    fn enum_variant_param_is_self_contained() {
        let (db, package) = db_with(&[(
            "main.baml",
            r#"
            enum Status { Active Inactive }
            function v(s: Status.Active) -> int { 1 }
            "#,
        )]);
        let listing = list_functions_with_metadata(&db, package);
        assert_eq!(
            params_json(&listing, "v")[0]["schema"],
            json!({ "type": "enumVariant", "name": "user.Status", "value": "Active" })
        );
    }

    #[test]
    fn non_nullable_union_lists_variants() {
        let (db, package) = db_with(&[(
            "main.baml",
            "function u(x: int | string, y: (int | string)?) -> int { 1 }",
        )]);
        let listing = list_functions_with_metadata(&db, package);
        let params = params_json(&listing, "u");
        assert_eq!(
            params[0]["schema"],
            json!({ "type": "union",
                    "variants": [ { "type": "int" }, { "type": "string" } ] })
        );
        assert_eq!(
            params[1]["schema"],
            json!({ "type": "optional", "inner": { "type": "union",
                    "variants": [ { "type": "int" }, { "type": "string" } ] } })
        );
    }

    #[test]
    fn tuple_lists_its_slot_schemas_in_order() {
        let (db, package) = db_with(&[(
            "main.baml",
            r#"
            class Point { x int }
            function t(a: (int, string), b: (Point,), c: (int, (bool, float?))[]) -> int { 1 }
            "#,
        )]);
        let listing = list_functions_with_metadata(&db, package);
        let params = params_json(&listing, "t");
        assert_eq!(
            params[0]["schema"],
            json!({ "type": "tuple",
                    "elements": [ { "type": "int" }, { "type": "string" } ] })
        );
        assert_eq!(
            params[1]["schema"],
            json!({ "type": "tuple",
                    "elements": [ { "type": "ref", "name": "user.Point" } ] })
        );
        assert_eq!(
            params[2]["schema"],
            json!({ "type": "list", "item": { "type": "tuple", "elements": [
                { "type": "int" },
                { "type": "tuple", "elements": [
                    { "type": "bool" },
                    { "type": "optional", "inner": { "type": "float" } },
                ] },
            ] } })
        );
        assert!(types_json(&listing)["user.Point"].is_object());
    }

    #[test]
    fn unresolved_param_type_degrades_to_unsupported() {
        let (db, package) = db_with(&[("main.baml", "function bad(x: Nope) -> int { 1 }")]);
        let listing = list_functions_with_metadata(&db, package);
        assert_eq!(
            params_json(&listing, "bad")[0]["schema"]["type"],
            "unsupported"
        );
    }

    #[test]
    fn generic_param_degrades_to_unsupported() {
        let (db, package) = db_with(&[("main.baml", "function id<T>(x: T) -> T { x }")]);
        let listing = list_functions_with_metadata(&db, package);
        assert_eq!(
            params_json(&listing, "id")[0]["schema"]["type"],
            "unsupported"
        );
    }

    #[test]
    fn dependency_package_class_expands_through_its_interface() {
        let (db, package) = db_with(&[(
            "main.baml",
            "function d(d: baml.time.PlainDate) -> int { 1 }",
        )]);
        let listing = list_functions_with_metadata(&db, package);
        assert_eq!(
            params_json(&listing, "d")[0]["schema"],
            json!({ "type": "ref", "name": "baml.time.PlainDate" })
        );
        let entry = &types_json(&listing)["baml.time.PlainDate"];
        assert_eq!(entry["kind"], "class");
        assert_eq!(
            entry["fields"][0],
            json!({ "name": "_days", "schema": { "type": "int" } })
        );
    }

    #[test]
    fn media_param_carries_its_kind() {
        let (db, package) = db_with(&[("main.baml", "function med(i: image) -> int { 1 }")]);
        let listing = list_functions_with_metadata(&db, package);
        assert_eq!(
            params_json(&listing, "med")[0]["schema"],
            json!({ "type": "media", "kind": "image" })
        );
    }

    #[test]
    fn param_with_default_sets_has_default() {
        let (db, package) = db_with(&[(
            "main.baml",
            "function pair(a: int, b: int) -> int { a + b }\nfunction def(x: int, y: int = pair(b = 2, a = 1)) -> int { 1 }",
        )]);
        let listing = list_functions_with_metadata(&db, package);
        let params = params_json(&listing, "def");
        assert_eq!(params[0]["hasDefault"], false);
        assert_eq!(params[1]["hasDefault"], true);
        assert_eq!(params[1]["defaultExpression"], "pair(b = 2, a = 1)");
        assert_eq!(params[1]["schema"], json!({ "type": "int" }));
    }

    const LLM_FIXTURE: &str = r##"
const GPT4 = openai.ResponsesClient.new(model = "gpt-4o");

function extract(text: string) -> string {
  client: GPT4
  prompt: `${text} ${ctx.output_format()}`
}

function plain(x: int) -> int { x }
"##;

    #[test]
    fn injected_client_param_is_dropped_from_llm_functions() {
        let (db, package) = db_with(&[("main.baml", LLM_FIXTURE)]);
        let listing = list_functions_with_metadata(&db, package);
        assert_eq!(
            params_json(&listing, "extract"),
            json!([
                { "name": "text", "hasDefault": false, "schema": { "type": "string" } },
            ])
        );
        assert_eq!(
            params_json(&listing, "plain"),
            json!([
                { "name": "x", "hasDefault": false, "schema": { "type": "int" } },
            ])
        );
    }

    #[test]
    fn wire_shape_matches_the_ts_golden_fixture() {
        let (db, package) = db_with(&[(
            "main.baml",
            r#"
            enum Color { Red Green Blue }
            class Nested { x int }
            class Person {
                name string
                age int?
                color Color
                nested Nested
            }
            type JSON = string | JSON[]
            enum Status { Active Inactive }
            function golden(p: Person, c: Color, j: JSON, s: Status.Active, l: string[], m: map<string, float>, u: int | string, i: image, t: (int, (Color,)?), x: int = 3) -> int { 1 }
            "#,
        )]);
        let listing = list_functions_with_metadata(&db, package);
        let actual = serde_json::json!({
            "params": params_json(&listing, "golden"),
            "types": types_json(&listing),
        });
        let golden: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../typescript2/pkg-playground/src/__fixtures__/param-schema-golden.json"
        ))
        .expect("golden fixture should contain valid JSON");
        assert_eq!(
            actual,
            golden,
            "wire shape drifted from the golden fixture; actual:\n{}",
            serde_json::to_string_pretty(&actual).unwrap()
        );
    }

    #[test]
    fn extraction_is_skipped_for_sub_functions_and_non_user_origins() {
        let (db, package) = db_with(&[("main.baml", LLM_FIXTURE)]);
        let listing = list_functions_with_metadata(&db, package);
        let skipped: Vec<_> = listing
            .functions
            .iter()
            .filter(|f| {
                f.is_sub_function || f.origin != crate::symbols::FunctionOrigin::UserDefined
            })
            .collect();
        assert!(
            !skipped.is_empty(),
            "fixture should produce companion/internal functions"
        );
        for function in skipped {
            assert!(
                function.params.is_none(),
                "expected no schema for {}",
                function.name
            );
        }
    }
}
