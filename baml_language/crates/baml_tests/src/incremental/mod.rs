mod scenarios;

use std::{
    path::Path,
    sync::{Arc, Mutex},
};

use baml_db::ProjectDatabase;
use salsa::{Database, Event, EventKind, Setter};

use crate::engine::TestDbExt;

pub struct IncrementalTestDb {
    db: ProjectDatabase,
    events: Arc<Mutex<Vec<Event>>>,
}

impl IncrementalTestDb {
    pub fn new() -> Self {
        let events = Arc::new(Mutex::new(Vec::new()));
        let mut db = ProjectDatabase::new_with_event_callback({
            let events = events.clone();
            Box::new(move |event| {
                events.lock().unwrap().push(event);
            })
        });
        db.workspace(Path::new("."));
        Self { db, events }
    }

    pub fn db_mut(&mut self) -> &mut ProjectDatabase {
        &mut self.db
    }

    pub fn db(&self) -> &ProjectDatabase {
        &self.db
    }

    pub fn clear_events(&self) {
        self.events.lock().unwrap().clear();
    }

    pub fn log_executed<R>(&self, f: impl FnOnce(&ProjectDatabase) -> R) -> (R, Vec<String>) {
        self.clear_events();
        let result = f(&self.db);
        let executed = self.extract_executed_queries();
        (result, executed)
    }

    fn extract_executed_queries(&self) -> Vec<String> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match &event.kind {
                EventKind::WillExecute { database_key } => {
                    let name = (&self.db as &dyn Database)
                        .ingredient_debug_name(database_key.ingredient_index());
                    Some(name.to_string())
                }
                _ => None,
            })
            .collect()
    }

    pub fn assert_executed<R>(
        &self,
        f: impl FnOnce(&ProjectDatabase) -> R,
        expected: &[(&str, usize)],
    ) -> R {
        let (result, executed) = self.log_executed(f);

        for (query_name, expected_count) in expected {
            let actual_count = executed.iter().filter(|s| s.contains(query_name)).count();
            assert_eq!(
                actual_count,
                *expected_count,
                "Query '{}' executed {} times, expected {} times.\n\
                 All executed queries:\n  {}",
                query_name,
                actual_count,
                expected_count,
                executed.join("\n  ")
            );
        }

        result
    }

    pub fn assert_not_executed<R>(
        &self,
        f: impl FnOnce(&ProjectDatabase) -> R,
        query_names: &[&str],
    ) -> R {
        let expected: Vec<_> = query_names.iter().map(|&name| (name, 0)).collect();
        self.assert_executed(f, &expected)
    }
}

impl Default for IncrementalTestDb {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use baml_db::baml_compiler2_hir;

    use super::*;

    #[test]
    fn test_basic_event_logging() {
        let mut test_db = IncrementalTestDb::new();

        let file = test_db.db_mut().file(
            "test.baml",
            r#"
class Foo {
    name: string
}
"#,
        );

        let (_, executed) = test_db.log_executed(|db| {
            let _ = baml_compiler2_hir::prime_file_semantic_index(db, file);
        });

        assert!(!executed.is_empty(), "Expected some queries to execute");

        assert!(
            executed.iter().any(|s| s.contains("parse_typed")),
            "Expected parse_typed to execute. Got: {:?}",
            executed
        );
    }

    #[test]
    fn test_caching_on_repeated_query() {
        let mut test_db = IncrementalTestDb::new();

        let file = test_db.db_mut().file(
            "test.baml",
            r#"
class Bar {
    value: int
}
"#,
        );

        test_db.assert_executed(
            |db| {
                let _ = baml_compiler2_hir::prime_file_semantic_index(db, file);
            },
            &[("parse_typed", 1)],
        );

        test_db.assert_executed(
            |db| {
                let _ = baml_compiler2_hir::prime_file_semantic_index(db, file);
            },
            &[("parse_typed", 0)],
        );
    }

    #[test]
    fn test_editing_file_invalidates_queries() {
        let mut test_db = IncrementalTestDb::new();

        let file = test_db.db_mut().file(
            "test.baml",
            r#"
class Original {
    field: string
}
"#,
        );

        let _ = test_db.log_executed(|db| {
            let _ = baml_compiler2_hir::prime_file_semantic_index(db, file);
        });

        file.set_text(test_db.db_mut()).to(r#"
class Modified {
    field: string
}
"#
        .to_string());

        let (_, executed) = test_db.log_executed(|db| {
            let _ = baml_compiler2_hir::prime_file_semantic_index(db, file);
        });

        assert!(
            executed.iter().any(|s| s.contains("parse_typed")),
            "Expected parse_typed to re-execute after modification. Got: {:?}",
            executed
        );
    }

    #[test]
    fn test_whitespace_only_change() {
        let mut test_db = IncrementalTestDb::new();

        let file = test_db.db_mut().file(
            "test.baml",
            r#"class Foo {
    name: string
}"#,
        );

        let _ = test_db.log_executed(|db| {
            let _ = baml_compiler2_hir::prime_file_semantic_index(db, file);
        });

        file.set_text(test_db.db_mut()).to(r#"class Foo {
    name: string
}

"#
        .to_string());

        let (_, executed) = test_db.log_executed(|db| {
            let _ = baml_compiler2_hir::prime_file_semantic_index(db, file);
        });

        assert!(
            executed.iter().any(|s| s.contains("parse_typed")),
            "Expected parse_typed to re-execute after whitespace change"
        );
    }
}
