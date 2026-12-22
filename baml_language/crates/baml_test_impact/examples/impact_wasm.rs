//! WebAssembly adapter for the test-impact design page.

fn main() {}

#[cfg(target_arch = "wasm32")]
mod demo {
    use std::{
        collections::{BTreeMap, BTreeSet},
        path::Path,
    };

    use baml_base::SourceRoot;
    use baml_db::{ProjectDatabase, SourceRootKind, SourceRootSpec};
    use baml_test_impact::{
        Assumptions, Fingerprint, ImpactGraph, ImpactSnapshot, Reason, Selection,
    };
    use serde_json::json;
    use wasm_bindgen::prelude::*;

    const PROJECT: &str = "/impact-demo";
    type Files = BTreeMap<String, String>;

    #[wasm_bindgen]
    pub struct Session {
        db: ProjectDatabase,
        package: SourceRoot,
        base: ImpactSnapshot,
        before: BTreeMap<String, Fingerprint>,
    }

    #[wasm_bindgen]
    impl Session {
        #[wasm_bindgen(constructor)]
        pub fn new(files: &str) -> Result<Session, JsError> {
            let mut db = ProjectDatabase::new();
            db.ensure_stdlib_sources();
            let package = db
                .add_source_root(SourceRootSpec::new(PROJECT, SourceRootKind::Workspace))
                .map_err(|err| JsError::new(&err.to_string()))?;
            let graph = load(&mut db, package, files)?;
            Ok(Self {
                db,
                package,
                base: graph.snapshot(),
                before: graph.text_fingerprints().into_iter().collect(),
            })
        }

        pub fn analyze(&mut self, files: &str) -> Result<String, JsError> {
            let graph = load(&mut self.db, self.package, files)?;
            let head = graph.snapshot();
            let after: BTreeMap<_, _> = graph.text_fingerprints().into_iter().collect();
            let changed: Vec<_> = after
                .iter()
                .filter_map(|(key, hash)| (self.before.get(key) != Some(hash)).then_some(key))
                .collect();
            let removed: Vec<_> = self
                .before
                .keys()
                .filter(|key| !after.contains_key(*key))
                .collect();
            let spans: BTreeMap<_, _> = graph.spans().into_iter().collect();
            let decls: Vec<_> = spans
                .iter()
                .filter_map(|(key, span)| {
                    let (file, _) = key.split_once("::")?;
                    Some(json!({"key": key, "file": file, "start": span.start, "end": span.end}))
                })
                .collect();
            let selection = baml_test_impact::select(&self.base, &head, &Assumptions::default());
            let all = match &selection {
                Selection::All { reasons } => Some(reasons),
                Selection::Some(_) => None,
            };
            let tests: Vec<_> = head
                .roots
                .iter()
                .filter(|root| matches!(root.kind, baml_test_impact::RootKind::Test { .. }))
                .filter_map(|root| {
                    let (file, _) = root.key.split_once("::test:")?;
                    let span = spans.get(&root.key)?;
                    let whole_package = graph.reaches_whole_package(&root.key).unwrap_or(false);
                    let reaches = if whole_package {
                        graph.keys()
                    } else {
                        graph.closure(&root.key).unwrap_or_default()
                    };
                    let reached_changed: Vec<_> = reaches
                        .iter()
                        .filter(|key| self.before.get(*key) != after.get(*key))
                        .collect();
                    let reason = match &selection {
                        Selection::Some(tests) => tests.reasons.get(&root.key),
                        Selection::All { .. } => None,
                    };
                    let reads_environment = root.io(&BTreeSet::new()).reads_environment;
                    let reason = reason.map(|reason| match reason {
                        Reason::Added => json!({"kind": "added"}),
                        Reason::HasEffects { .. } if reads_environment => {
                            json!({"kind": "environment"})
                        }
                        Reason::HasEffects { .. } => json!({"kind": "files"}),
                        Reason::SharedState { via, .. } => json!({"kind": "shared", "via": via}),
                        Reason::RequiredWriter { for_test, .. } => {
                            json!({"kind": "shared", "via": for_test})
                        }
                        Reason::ContainerRunner { via, .. } => {
                            json!({"kind": "shared", "via": via})
                        }
                        Reason::CollectorChanged { .. } | Reason::Changed => {
                            json!({"kind": "changed"})
                        }
                    });
                    Some(json!({
                        "key": root.key,
                        "file": file,
                        "start": span.start,
                        "end": span.end,
                        "selected": all.is_some() || reason.is_some(),
                        "reason": reason,
                        "reads_environment": reads_environment,
                        "reads_mutable": root.reads_mutable,
                        "writes_mutable": root.writes_mutable,
                        "whole_package": whole_package,
                        "reaches": reaches,
                        "reached_changed": reached_changed,
                    }))
                })
                .collect();
            Ok(
                json!({"tests": tests, "decls": decls, "changed": changed, "removed": removed, "all": all})
                    .to_string(),
            )
        }
    }

    fn load(
        db: &mut ProjectDatabase,
        package: SourceRoot,
        json: &str,
    ) -> Result<ImpactGraph, JsError> {
        let files: Files = serde_json::from_str(json)?;
        let entries: Vec<_> = files
            .into_iter()
            .map(|(name, text)| (Path::new(PROJECT).join(name), text))
            .collect();
        db.set_root_files(
            package,
            entries
                .iter()
                .map(|(path, text)| (path.as_path(), text.as_str())),
        )
        .map_err(|error| JsError::new(&error.to_string()))?;
        if let Err(refused) = baml_db::CheckedWorld::collect(db, package) {
            return Err(JsError::new(&format!("{:?}", refused.errors())));
        }
        Ok(ImpactGraph::build(db, package))
    }
}
