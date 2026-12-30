//! Which types an `implement` header may name.

use super::support::make_db;
use crate::engine::TestDbExt;

/// Every diagnostic of `source`: its code and message.
fn messages(source: &str) -> Vec<String> {
    let mut db = make_db();
    db.file("test.baml", source);
    baml_db::collect_compiler2_diagnostics(&db)
        .into_iter()
        .map(|diagnostic| {
            format!(
                "{} {}",
                diagnostic.code(),
                diagnostic.message_with_primary_label()
            )
        })
        .collect()
}

#[test]
fn the_orphan_rule_judges_the_type_an_alias_denotes() {
    let messages = messages(
        r#"
class Local {}
class Generic<T> { v: T }
type Name = Local
type Applied<T> = Generic<T>
type Number = int
type Same<T> = T

implement baml.ops.Add<int> for Name {
    type Output = int
    function add(self, rhs: int) -> int throws never { rhs }
}
implement<T> baml.ops.Add<int> for Applied<T> {
    type Output = int
    function add(self, rhs: int) -> int throws never { rhs }
}
implement baml.ops.Add<Name> for int {
    type Output = int
    function add(self, rhs: Local) -> int throws never { self }
}
implement baml.ops.Add<string> for Number {
    type Output = int
    function add(self, rhs: string) -> int throws never { self }
}
implement<T> baml.ops.Add<Local> for Same<T> {
    type Output = int
    function add(self, rhs: Local) -> int throws never { 1 }
}
"#,
    );
    let orphans: Vec<&String> = messages
        .iter()
        .filter(|message| message.starts_with("E0139"))
        .collect();
    assert_eq!(orphans.len(), 2, "{messages:#?}");
    assert!(orphans[0].contains("can only be implemented for a local type"));
    assert!(orphans[1].contains("before the uncovered parameter `T`"));
}
