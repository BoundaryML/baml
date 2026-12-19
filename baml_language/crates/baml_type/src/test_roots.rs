use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};

use baml_base::{LangPackage, LangRoots, Name, SourceRoot, SourceRootKind};

use crate::{DeclName, Ty, unify::AliasEquivCtx};

struct World {
    db: salsa::DatabaseImpl,
    roots: HashMap<String, SourceRoot>,
}

const PRELUDE: [&str; 8] = ["ai", "app", "baml", "dep", "me", "other", "reflect", "user"];

static WORLD: LazyLock<Mutex<World>> = LazyLock::new(|| {
    let mut world = World {
        db: salsa::DatabaseImpl::default(),
        roots: HashMap::new(),
    };
    for package in PRELUDE {
        create(&mut world, package);
    }
    Mutex::new(world)
});

fn create(world: &mut World, package: &str) -> SourceRoot {
    let World { db, roots } = world;
    let unnamed = package == "user";
    let root = SourceRoot::new(
        db,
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
    roots.insert(package.to_string(), root);
    root
}

pub(crate) fn root(package: &str) -> SourceRoot {
    let mut world = WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(root) = world.roots.get(package) {
        return *root;
    }
    create(&mut world, package)
}

pub(crate) fn local(name: Name) -> DeclName {
    DeclName::in_root(root("user"), Vec::new(), name)
}

pub(crate) fn new(package: Name, namespace: Vec<Name>, name: Name) -> DeclName {
    DeclName::in_root(root(package.as_str()), namespace, name)
}

pub(crate) fn lang() -> LangRoots {
    LangPackage::ALL
        .into_iter()
        .fold(LangRoots::default(), |lang, package| {
            lang.with(package, root(package.manifest_name()))
        })
}

pub(crate) fn class(name: &str) -> Ty {
    Ty::Class(local(Name::new(name)), Box::new([]))
}

pub(crate) fn class_with_args(name: &str, args: Vec<Ty>) -> Ty {
    Ty::Class(local(Name::new(name)), args.into())
}

pub(crate) fn alias_ctx(aliases: &std::collections::HashMap<DeclName, Ty>) -> AliasEquivCtx<'_> {
    AliasEquivCtx {
        aliases,
        lang: lang(),
        tuple_elements: crate::unify::TupleElements::StopAtDisjoint,
    }
}
