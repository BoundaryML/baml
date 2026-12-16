//! Generates the Rust crates of a BAML package that has Rust functions.
//!
//! [`baml_rust_workspace::package`] writes the code. This module asks the
//! compiler what the package has.

use std::{collections::HashMap, convert::Infallible, path::PathBuf};

use anyhow::{Context as _, Result};
use baml_bcu::{BcuModule, FuncKey, LocalTypeDecl, mangle_package_id, mir::MirFunctionKind};
use baml_db::{
    ProjectDatabase, SourceRoot,
    baml_compiler2_hir::package::{lang_roots, visible_packages},
    baml_compiler2_hir_ty::package_interface::{interface_digest, package_interface},
};
use baml_rust_workspace::package::{
    GeneratedPackage, Locations, PackageId, PackageInput, PackageInterface, RustFunction,
    VisiblePackage, generate_package,
};

/// The name that a package has for itself.
const OWN_NAME: &str = "root";

/// Whether the package has a Rust function or a Rust class, so that it needs
/// Rust crates at all.
pub(crate) fn has_rust(bcu: &BcuModule) -> bool {
    let has_function = bcu.funcs.locals().iter().any(|function| {
        matches!(
            function.body.kind,
            MirFunctionKind::Builtin { rust: Some(_), .. }
        )
    });
    let has_class = bcu
        .type_defs
        .locals()
        .iter()
        .any(|ty| matches!(&ty.decl, LocalTypeDecl::Class(class) if class.rust.is_some()));
    has_function || has_class
}

/// Generates the crates of the package `name` at `root`.
pub(crate) fn generate(
    db: &ProjectDatabase,
    root: SourceRoot,
    name: &str,
    bcu: &BcuModule,
    rust_files: Vec<PathBuf>,
    locations: &Locations,
) -> Result<GeneratedPackage> {
    let lang = lang_roots(db);
    let visible = visible_packages(db, root);
    let ids: HashMap<SourceRoot, PackageId> = visible
        .iter()
        .enumerate()
        .map(|(index, package)| (*package, PackageId(index)))
        .collect();
    let interfaces: Vec<PackageInterface> = visible
        .iter()
        .map(|package| {
            // A package only mentions what it depends on, so its types are from
            // packages that are visible here too.
            let interface = package_interface(db, *package)
                .try_map_heads(&mut |head| Ok::<_, Infallible>(head.map_key(|root| ids[root])));
            match interface {
                Ok(interface) => interface,
                Err(never) => match never {},
            }
        })
        .collect();

    let edges = root.dependencies(db);
    let packages = visible
        .iter()
        .zip(&interfaces)
        .map(|(package, interface)| {
            let language = lang.package_of(*package);
            let module = if *package == root {
                Some(OWN_NAME.to_owned())
            } else {
                edges
                    .iter()
                    .find(|edge| edge.root == *package)
                    .map(|edge| edge.name.to_string())
            };
            let visible = VisiblePackage {
                module,
                symbol_id: mangle_package_id(language, &interface_digest(db, *package)),
                interface,
                is_baml: language == Some(baml_db::LangPackage::Baml),
            };
            (ids[package], visible)
        })
        .collect();

    let input = PackageInput {
        name,
        own: ids[&root],
        packages,
        functions: rust_functions(bcu),
        rust_files,
    };
    generate_package(&input, locations)
        .with_context(|| format!("cannot generate the Rust code of package `{name}`"))
}

fn rust_functions(bcu: &BcuModule) -> Vec<RustFunction<'_>> {
    let mut functions = Vec::new();
    for function in bcu.funcs.locals() {
        let MirFunctionKind::Builtin {
            rust: Some(meta), ..
        } = &function.body.kind
        else {
            continue;
        };
        let (namespace, class, name) = match &function.key {
            FuncKey::Free(path) => (path.namespace().clone(), None, path.name().clone()),
            // The type of a method is in the same package. The generator reports
            // functions of interfaces by name, as it has no trait for them.
            FuncKey::Method { class: ty, name }
            | FuncKey::InterfaceDefault {
                interface: ty,
                name,
            } => {
                let ty = &bcu.type_defs.locals()[ty.as_usize()];
                (ty.namespace.clone(), Some(ty.name.clone()), name.clone())
            }
            FuncKey::ImplMethod { name, .. } => (Vec::new(), None, name.clone()),
            FuncKey::GlobalInit(_) | FuncKey::PackageInit | FuncKey::TestInit => continue,
        };
        functions.push(RustFunction {
            namespace,
            class,
            name,
            meta,
            signature: function
                .body
                .signature
                .as_ref()
                .expect("a function that is written in a file has a signature"),
        });
    }
    functions
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path, process::Command};

    use baml_db::{
        baml_compiler_diagnostics::Severity, baml_compiler2_emit::OptLevel,
        baml_compiler2_mir::lower_package_local, collect_compiler2_diagnostics,
        testing::TestDbExt as _,
    };

    use super::*;

    const SAMPLE: &str = r#"
enum Color { Red Green }
enum type_ { Fast }
class User { email: string, age: int?, tags: string[], friend: Friend? }
class Friend { name: string }
class Node { value: int, children: Node[] }
class Report { user: User, score: float, by: map<string, int>, extra: unknown, color: Color }
class Holder { call: (int) -> string throws never, session: Session }
class Box<T> { item: T }
class ParseError { message: string }
class AuthError { reason: string, code: int }
class Odd { read: int, clone: string, self_: bool, type: string }
class Result { ok: bool }
class Empty {}
type Level = "low" | "high" | 3 | true
type Shape = User | Friend | string | int[]
type Tree = int | Tree[]
type Errors = ParseError | AuthError

rust class Session {
    rust function open(name: string) -> Session throws ParseError
    rust function name(self) -> string
    rust function merge(self, other: Session) -> Session
    //rust:gc
    rust function touch(self, users: User[]) -> null
    //rust:async
    //rust:gc
    rust function load(self, key: string) -> User? throws AuthError
}
rust class Plain {}

class Account {
    id: int,
    rust function hash(self, salt: string) -> string
    rust function parse(text: string) -> Account throws ParseError
}

rust function add(a: int, b: int) -> int
rust function is_even(a: int) -> bool
rust function nothing() -> null
rust function greet(name: string) -> string
rust function newest(a: User, b: User) -> User
rust function divide(a: int, b: int) -> int throws ParseError | AuthError
rust function again(a: int) -> int throws ParseError | AuthError | string
rust function aliased(a: int) -> int throws Errors
rust function level(level: Level, color: Color) -> Level?
rust function shape(shape: Shape) -> Shape
rust function inline(shape: int | string) -> User | null | float
rust function first<T>(items: T[]) -> T?
rust function tree(tree: Tree, data: json) -> json
rust function tuples(pair: (int, User)) -> (string, int)
rust function odd(type: Odd, baml: int, result: Result) -> Result
rust function maps(teams: map<string, User[]>) -> map<string, int>
rust function bytes(data: uint8array, big: bigint) -> uint8array
rust function boxed(b: Box<int>) -> int
rust function make(n: int) -> User[]
rust function sessions(all: Session[], plain: Plain?) -> Session?
//rust:gc
rust function rename(user: User, name: string) -> Report
//rust:gc
rust function typed<T>(item: T) -> T[]
//rust:async
//rust:gc
rust function each(users: User[], f: (User) -> string throws AuthError) -> string[] throws AuthError
//rust:async
//rust:gc
rust function run(f: (int) -> int) -> int
//rust:async
//rust:gc
rust function node(node: Node) -> Node throws unknown
"#;

    #[test]
    fn generated_crates_compile() {
        let mut db = ProjectDatabase::new();
        let root = db.workspace(Path::new("/sample/baml_src"));
        db.file("/sample/baml_src/main.baml", SAMPLE);
        db.file(
            "/sample/baml_src/oauth/main.baml",
            "class Grant { by: root.User }\nrust function login(user: root.User) -> Grant\n\
             rust function resume(s: root.Session) -> root.Session\n",
        );
        let errors: Vec<_> = collect_compiler2_diagnostics(&db)
            .into_iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .map(|diagnostic| format!("{diagnostic:?}"))
            .collect();
        assert!(errors.is_empty(), "{errors:#?}");
        let bcu = lower_package_local(&db, root, OptLevel::Zero)
            .as_ref()
            .unwrap();
        assert!(has_rust(bcu));

        let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("../baml_native_rt");
        let locations = Locations {
            runtime: baml_rust_workspace::RuntimeDepSpec::Path(runtime.canonicalize().unwrap()),
            user_crate: "../sample".into(),
            user_crate_name: "sample".into(),
            types_crate: "../baml_sample".into(),
        };
        let generated = generate(&db, root, "sample", bcu, Vec::new(), &locations).unwrap();

        let dir = std::env::var_os("SAMPLE_DIR")
            .map_or_else(|| tempfile::tempdir().unwrap().keep(), PathBuf::from);
        let write = |path: PathBuf, text: &str| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        for part in [&generated.types, &generated.connectors] {
            for (path, text) in &part.files {
                write(dir.join(&part.name).join(path), text);
            }
        }
        write(dir.join("sample/src/lib.rs"), &generated.starter);
        write(
            dir.join("sample/Cargo.toml"),
            "[package]\nname = \"sample\"\nedition = \"2024\"\n[dependencies]\n\
             baml_sample = { path = \"../baml_sample\" }\n\
             [lints.rust]\nrefining_impl_trait = \"allow\"\nunused_variables = \"allow\"\n",
        );
        write(
            dir.join("Cargo.toml"),
            "[workspace]\nresolver = \"3\"\nmembers = [\"*\"]\nexclude = [\"target\"]\n",
        );
        let lock = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
        fs::copy(lock, dir.join("Cargo.lock")).unwrap();
        let output = Command::new("cargo")
            .args(["check", "--offline", "--workspace"])
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "in {}\n{}",
            dir.display(),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
