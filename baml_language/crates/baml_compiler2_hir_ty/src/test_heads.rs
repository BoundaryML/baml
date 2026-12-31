use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};

use baml_base::{LangPackage, LangRoots, Name, SourceRoot, SourceRootKind, SourceRootTable};
use baml_type::DeclName;

use crate::render::Viewpoint;

#[salsa::db]
#[derive(Clone, Default)]
pub(crate) struct TestDb {
    storage: salsa::Storage<Self>,
    pub(crate) roots: Option<SourceRootTable>,
}

#[salsa::db]
impl salsa::Database for TestDb {}

#[salsa::db]
impl baml_compiler2_hir::Db for TestDb {
    fn source_roots(&self) -> SourceRootTable {
        self.roots.expect("table present from construction")
    }
}

struct World {
    /// A database handle is not `Sync` (its query stack is thread-local), so
    /// the shared one lives behind a lock and each test thread works on a
    /// clone ([`db`]). Nothing is ever mutated after construction.
    db: Mutex<TestDb>,
    roots: HashMap<&'static str, SourceRoot>,
}

const PACKAGES: [&str; 24] = [
    "ai",
    "anthropic",
    "app",
    "argpkg",
    "assert",
    "ast",
    "aws",
    "baml",
    "claude_code",
    "codex",
    "dep",
    "google",
    "ifacepkg",
    "log",
    "me",
    "openai",
    "pinpkg",
    "reflect",
    "sap",
    "testing",
    "trace",
    "typesafeai",
    "user",
    "vercel",
];

static WORLD: LazyLock<World> = LazyLock::new(|| {
    let mut db = TestDb::default();
    let mut roots = HashMap::new();
    let mut table = Vec::new();
    // Created in the list's alphabetical order, so root ids — and the canonical
    // order of heads across packages — match the name order the tests were
    // written against.
    for package in PACKAGES {
        let unnamed = package == "user";
        let root = SourceRoot::new(
            &db,
            if unnamed {
                SourceRootKind::Workspace
            } else {
                SourceRootKind::Stdlib
            },
            (!unnamed).then(|| Name::new(package)),
            Vec::new(),
            None,
            Vec::new(),
        );
        roots.insert(package, root);
        table.push(root);
    }
    db.roots = Some(SourceRootTable::new(&db, table));
    World {
        db: Mutex::new(db),
        roots,
    }
});

thread_local! {
    /// This thread's handle on the world's database, leaked so a viewpoint
    /// over it can be `'static` (one handle per test thread, for the life of
    /// the test process).
    static DB: &'static TestDb = Box::leak(Box::new(
        WORLD
            .db
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone(),
    ));
}

pub(crate) fn db() -> &'static TestDb {
    DB.with(|db| *db)
}

pub(crate) fn root(package: &str) -> SourceRoot {
    WORLD.roots.get(package).copied().unwrap_or_else(|| {
        panic!("test package `{package}` is not in `test_heads::PACKAGES`; add it there")
    })
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "mirrors the wire constructor's signature so tests read the same"
)]
pub(crate) fn new(package: Name, namespace: Vec<Name>, name: Name) -> DeclName {
    DeclName::in_root(root(package.as_str()), namespace, name)
}

pub(crate) fn local(name: Name) -> DeclName {
    DeclName::in_root(root("user"), Vec::new(), name)
}

pub(crate) fn lang() -> LangRoots {
    LangPackage::ALL
        .into_iter()
        .fold(LangRoots::default(), |lang, package| {
            lang.with(package, root(package.manifest_name()))
        })
}

pub(crate) fn viewpoint() -> Viewpoint<'static> {
    Viewpoint::user_facing(db(), root("user"))
}

pub(crate) fn make_test_db(source: &str) -> (TestDb, SourceRoot) {
    use salsa::Setter as _;

    let mut db = TestDb::default();
    let root = SourceRoot::new(
        &db,
        SourceRootKind::Workspace,
        None,
        Vec::new(),
        None,
        Vec::new(),
    );
    let file = baml_base::SourceFile::new(
        &db,
        source.to_string(),
        baml_base::SourcePath::new("test.baml").unwrap(),
        baml_base::FileId::new(0),
        root,
    );
    root.set_files(&mut db).to(vec![file]);
    db.roots = Some(SourceRootTable::new(&db, vec![root]));
    (db, root)
}
