pub fn all_env_var_names(db: &dyn baml_compiler2_hir::Db) -> Vec<String> {
    let files = baml_compiler2_hir::compiler2_all_files(db);
    let mut names = std::collections::BTreeSet::new();
    for file in files {
        db.unwind_if_revision_cancelled();
        for env_ref in baml_compiler2_hir::file_env_var_refs(db, file) {
            names.insert(env_ref.name.clone());
        }
    }
    names.into_iter().collect()
}
