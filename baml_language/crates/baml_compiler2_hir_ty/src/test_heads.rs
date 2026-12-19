use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};

use baml_base::{LangPackage, LangRoots, Name, SourceRoot, SourceRootKind, SourceRootTable};
use baml_type::{DeclName, Ty, unify::AliasEquivCtx};

use crate::render::Viewpoint;

#[salsa::db]
#[derive(Clone)]
pub(crate) struct TestDb {
    storage: salsa::Storage<Self>,
    roots: Option<SourceRootTable>,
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
    db: Mutex<TestDb>,
    roots: HashMap<&'static str, SourceRoot>,
}

const PACKAGES: [&str; 23] = [
    "ai",
    "anthropic",
    "app",
    "argpkg",
    "assert",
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
    "other",
    "pinpkg",
    "reflect",
    "testing",
    "trace",
    "typesafeai",
    "user",
    "vercel",
];

static WORLD: LazyLock<World> = LazyLock::new(|| {
    let mut db = TestDb {
        storage: salsa::Storage::default(),
        roots: None,
    };
    let mut roots = HashMap::new();
    let mut table = Vec::new();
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
    static DB: &'static TestDb = Box::leak(Box::new(
        WORLD
            .db
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone(),
    ));
}

fn db() -> &'static TestDb {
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

pub(crate) fn alias_ctx(aliases: &dyn baml_type::unify::AliasMap) -> AliasEquivCtx<'_> {
    AliasEquivCtx {
        aliases,
        lang: lang(),
        tuple_elements: baml_type::unify::TupleElements::StopAtDisjoint,
    }
}

static NO_ALIASES: LazyLock<HashMap<DeclName, Ty>> = LazyLock::new(HashMap::new);

pub(crate) fn no_aliases() -> AliasEquivCtx<'static> {
    alias_ctx(&*NO_ALIASES)
}

pub(crate) fn viewpoint() -> Viewpoint<'static> {
    Viewpoint::user_facing(db(), root("user"))
}

pub(crate) fn make_test_db(source: &str) -> (TestDb, SourceRoot) {
    use salsa::Setter as _;

    let mut db = TestDb {
        storage: salsa::Storage::default(),
        roots: None,
    };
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
