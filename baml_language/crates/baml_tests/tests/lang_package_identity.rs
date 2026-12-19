use baml_base::Name;
use baml_compiler2_emit::OptLevel;
use baml_db::{CheckedWorld, ProjectDatabase, SourceRootKind, SourceRootSpec};
use baml_tests::engine::{TestDbExt, run_compiled};
use bex_external_types::BexExternalValue;
use indexmap::IndexMap;

#[tokio::test]
async fn a_root_named_like_a_language_package_does_not_capture_stdlib_lookups() {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let root = db
        .add_source_root(
            SourceRootSpec::new("/named-baml", SourceRootKind::Workspace).named(Name::new("baml")),
        )
        .expect("a workspace root may carry any manifest name");
    db.file(
        "/named-baml/toml/toml.baml",
        r#"
        class Table {
            decoy int
        }

        class ParseError {
            decoy string
        }
        "#,
    );
    db.file(
        "/named-baml/main.baml",
        r#"
        function parsed() -> string {
            string.from(baml.toml.Table.parse("a = 1").to_json())
        }

        function failed() -> string {
            {
                baml.toml.Table.parse("a = ");
                "parsed"
            } catch (e) {
                baml.toml.ParseError => "parse error"
            }
        }
        "#,
    );
    let program = CheckedWorld::collect(&db, root)
        .expect("the world checks")
        .compile(OptLevel::One)
        .expect("the program compiles");
    let output = run_compiled(program.clone(), "baml.parsed", IndexMap::new(), false).await;
    assert_eq!(
        output.result.expect("`parsed` runs"),
        BexExternalValue::String("{\"a\": 1}".into())
    );
    let output = run_compiled(program, "baml.failed", IndexMap::new(), false).await;
    assert_eq!(
        output.result.expect("`failed` runs"),
        BexExternalValue::String("parse error".into())
    );
}
