//! Which features the Rust libraries of a project have.
//!
//! Cargo picks the features of a library from the crates that one command
//! builds. So two programs with other packages would compile the same library
//! twice, with other features. Here baml asks Cargo which features each library
//! has when all packages of the project are built together. Each program names
//! the libraries that it uses with those features in its `Cargo.toml`, and can
//! use what Cargo compiled for another one.
//!
//! Cargo only reads the `Cargo.toml` files for that, so it does not matter
//! whether the Rust of the other packages compiles. But the features that they
//! ask for have to work on the platform of the program.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, bail};
use baml_rust_workspace::package::VERSIONS_CRATE;

use super::{CARGO_TOML, RustDirs, cargo::Cargo, real_path, slashes};

/// The feature of a crate in `.baml/rust/versions/` that turns on the libraries
/// which its package always uses.
pub(super) const USED_FEATURE: &str = "baml_used";

/// The crate that all Rust of baml packages is compiled with.
const RUNTIME: &str = "baml_native_rt";

const CRATES_IO: &str = "registry+https://github.com/rust-lang/crates.io-index";

// ── The crates of the packages ───────────────────────────────────────────────

/// The crates of a Cargo workspace whose libraries end up in programs.
pub(super) struct Members {
    /// Those that the users wrote for their packages.
    own: Vec<Member>,
    /// Those that stand for packages outside the project.
    outside: Vec<Member>,
}

struct Member {
    name: String,
    /// For `cargo --package`.
    id: String,
    features: Vec<String>,
}

#[derive(serde::Deserialize)]
struct Metadata {
    packages: Vec<MetadataPackage>,
}

#[derive(serde::Deserialize)]
struct MetadataPackage {
    name: String,
    id: String,
    manifest_path: PathBuf,
    features: BTreeMap<String, Vec<String>>,
    dependencies: Vec<MetadataDependency>,
}

#[derive(serde::Deserialize)]
struct MetadataDependency {
    path: Option<PathBuf>,
}

impl Members {
    /// Those of the Cargo workspace in `dir`, in the project at `home`.
    pub(super) fn read(cargo: &Cargo, dir: &Path, home: &Path) -> Result<Self> {
        let command = || {
            let mut command = cargo.command(dir);
            command.args(["metadata", "--no-deps", "--format-version", "1"]);
            command
        };
        let output = cargo.run(command, |mut command| command.output())?;
        if !output.status.success() {
            bail!(
                "cannot read the Rust crates of {}\n\n{}",
                dir.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        let metadata: Metadata =
            serde_json::from_slice(&output.stdout).context("cannot read `cargo metadata`")?;
        let dirs = RustDirs::of(home);
        let (from_baml, generated) = (real_path(&dirs.rust()), real_path(&dirs.generated()));
        let mut members = Self {
            own: Vec::new(),
            outside: Vec::new(),
        };
        for package in metadata.packages {
            let uses_types = package.dependencies.iter().any(|dependency| {
                let path = dependency.path.as_deref().map(real_path);
                path.is_some_and(|path| path.starts_with(&generated))
            });
            let is_from_baml = real_path(&package.manifest_path).starts_with(&from_baml);
            let members = match is_from_baml {
                true if package.name.starts_with(VERSIONS_CRATE) => &mut members.outside,
                false if uses_types => &mut members.own,
                _ => continue,
            };
            members.push(Member {
                name: package.name,
                id: package.id,
                features: package.features.into_keys().collect(),
            });
        }
        Ok(members)
    }

    /// The names of the crates that the users wrote.
    pub(super) fn own(&self) -> impl Iterator<Item = &str> {
        self.own.iter().map(|member| &*member.name)
    }
}

// ── The libraries ────────────────────────────────────────────────────────────

/// Every library that the packages of a project use on one platform.
#[derive(Default)]
pub(super) struct Libraries {
    nodes: HashMap<Node, Vec<Node>>,
    /// The crates of the packages.
    roots: Vec<Node>,
    /// Where each name and version in the `Cargo.lock` is from.
    sources: HashMap<(String, String), Vec<String>>,
}

/// A library, compiled with some features.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Node {
    library: Library,
    /// Separated by commas.
    features: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Library {
    name: String,
    version: String,
    /// If it is a folder, and not downloaded.
    path: Option<PathBuf>,
    /// Runs while Cargo compiles: something that a `build.rs` uses, or a macro.
    is_for_build: bool,
}

impl Libraries {
    /// Those of `members` in the Cargo workspace in `dir`, whose `Cargo.lock` is
    /// complete.
    pub(super) fn read(
        cargo: &Cargo,
        dir: &Path,
        members: &Members,
        triple: &str,
        lockfile: &str,
    ) -> Result<Self> {
        let members: Vec<&Member> = members.own.iter().chain(&members.outside).collect();
        if members.is_empty() {
            return Ok(Self::default());
        }
        let command = || {
            let mut command = cargo.command(dir);
            command.args(["tree", "--locked", "--edges", "normal,build"]);
            command.args(["--target", triple, "--charset", "ascii"]);
            command.args(["--format", "{p}|{f}|"]);
            for member in &members {
                command.args(["--package", &member.id]);
                // Their libraries are optional, so that nothing compiles them.
                for feature in [USED_FEATURE, RUNTIME] {
                    let is_outside = member.name.starts_with(VERSIONS_CRATE);
                    if is_outside && member.features.iter().any(|name| name == feature) {
                        command.args(["--features", &format!("{}/{feature}", member.name)]);
                    }
                }
            }
            command
        };
        let output = cargo.run(command, |mut command| command.output())?;
        if !output.status.success() {
            bail!(
                "cannot read the Rust libraries of {}\n\n{}",
                dir.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        let mut libraries = Self::parse(&String::from_utf8_lossy(&output.stdout))?;
        libraries.sources = sources(lockfile)?;
        Ok(libraries)
    }

    /// Reads what `cargo tree` prints:
    ///
    /// ```text
    /// auth v0.1.0 (/project/packages/auth)||
    /// |-- serde v1.0.230|default,std|
    /// |   [build-dependencies]
    /// |   `-- cc v1.2.0||
    /// `-- serde v1.0.230|default,std| (*)
    /// ```
    fn parse(tree: &str) -> Result<Self> {
        let mut libraries = Self::default();
        // The libraries from the root to this line.
        let mut above: Vec<Node> = Vec::new();
        // At which depths the lines are under `[build-dependencies]`.
        let mut sections: Vec<bool> = Vec::new();
        for line in tree.lines().filter(|line| !line.is_empty()) {
            let mut rest = line;
            let mut depth = 0;
            while let Some(shorter) = ["|   ", "    ", "|-- ", "`-- "]
                .iter()
                .find_map(|indent| rest.strip_prefix(indent))
            {
                rest = shorter;
                depth += 1;
            }
            if rest.starts_with('[') {
                sections.truncate(depth + 1);
                sections.resize(depth + 1, false);
                sections.push(rest == "[build-dependencies]");
                continue;
            }
            sections.truncate(depth + 1);
            above.truncate(depth);
            let parent = above.last();
            let is_for_build = sections.get(depth) == Some(&true)
                || parent.is_some_and(|parent| parent.library.is_for_build);
            let node = Node::parse(rest, is_for_build)
                .filter(|_| above.len() == depth)
                .with_context(|| format!("cannot read this line of `cargo tree`: {line}"))?;
            match parent {
                Some(parent) => {
                    let uses = libraries.nodes.entry(parent.clone()).or_default();
                    uses.push(node.clone());
                }
                None => libraries.roots.push(node.clone()),
            }
            libraries.nodes.entry(node.clone()).or_default();
            above.push(node);
        }
        Ok(libraries)
    }

    /// The `[dependencies]` and `[build-dependencies]` that give the libraries
    /// of the crates `roots` the features that they have in the project.
    pub(super) fn with_features(
        &self,
        roots: &HashSet<String>,
        home: &Path,
    ) -> (toml::Table, toml::Table) {
        let mut features: BTreeMap<&Library, BTreeSet<&str>> = BTreeMap::new();
        for node in self.nodes.keys() {
            let all = features.entry(&node.library).or_default();
            all.extend(node.features.split(',').filter(|name| !name.is_empty()));
        }
        let is_root = |node: &&Node| roots.contains(&node.library.name);
        // Every program has the runtime.
        let runtime = |node: &&Node| node.library.name == RUNTIME;
        let mut next: Vec<&Node> = self.roots.iter().filter(is_root).collect();
        next.extend(self.nodes.keys().filter(runtime));
        let mut seen: HashSet<&Node> = next.iter().copied().collect();
        while let Some(node) = next.pop() {
            next.extend(self.nodes[node].iter().filter(|node| seen.insert(node)));
        }
        let used: BTreeSet<&Library> = seen.into_iter().map(|node| &node.library).collect();

        let versions = RustDirs::of(home).versions();
        // If the project is in a folder of another Cargo workspace, and Cargo
        // loads a crate of that one first, it takes it for the workspace of the
        // user's crates too. So no program names such a crate itself.
        let around: Vec<&Path> = home
            .ancestors()
            .skip(1)
            .filter(|folder| folder.join(CARGO_TOML).is_file())
            .collect();
        let cannot_be_named = |path: &PathBuf| {
            let is_around = around.iter().any(|folder| path.starts_with(folder));
            path.starts_with(&versions) || (is_around && !path.starts_with(home))
        };
        let (mut normal, mut build) = (toml::Table::new(), toml::Table::new());
        for library in used {
            let features: Vec<&str> = features[library].iter().copied().collect();
            if features.is_empty() || library.path.as_ref().is_some_and(cannot_be_named) {
                continue;
            }
            let Some(mut dependency) = self.source(library) else {
                continue;
            };
            dependency.insert("package".into(), library.name.clone().into());
            dependency.insert("default-features".into(), false.into());
            dependency.insert("features".into(), features.into());
            // A program can use two versions of one library.
            let name: String = format!("{}_{}", library.name, library.version)
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect();
            let section = if library.is_for_build {
                &mut build
            } else {
                &mut normal
            };
            section.insert(name, dependency.into());
        }
        (normal, build)
    }

    /// What a `Cargo.toml` has to say to get exactly this library. `None` if that
    /// is not clear. Then it only gets the features that the program asks for.
    fn source(&self, library: &Library) -> Option<toml::Table> {
        let mut dependency = toml::Table::new();
        if let Some(path) = &library.path {
            dependency.insert("path".into(), slashes(path).into());
            return Some(dependency);
        }
        let key = (library.name.clone(), library.version.clone());
        let [source] = &**self.sources.get(&key)? else {
            return None;
        };
        // Also for a repository, which can have two versions of one library.
        let version = library.version.split('+').next()?;
        dependency.insert("version".into(), format!("={version}").into());
        if let Some(git) = source.strip_prefix("git+") {
            let mut url = url::Url::parse(git).ok()?;
            for (name, value) in url.query_pairs() {
                if ["branch", "tag", "rev"].contains(&&*name) {
                    dependency.insert(name.into_owned(), value.into_owned().into());
                }
            }
            url.set_query(None);
            url.set_fragment(None);
            dependency.insert("git".into(), url.to_string().into());
            return Some(dependency);
        }
        if source != CRATES_IO {
            let index = source.strip_prefix("registry+").unwrap_or(source);
            dependency.insert("registry-index".into(), index.into());
        }
        Some(dependency)
    }
}

impl Node {
    /// Reads `name v1.0.0 (proc-macro) (/folder)|feature,feature| (*)`.
    fn parse(line: &str, is_for_build: bool) -> Option<Self> {
        let (line, _) = line.rsplit_once('|')?;
        let (package, features) = line.rsplit_once('|')?;
        let mut words = package.splitn(3, ' ');
        let (name, version) = (words.next()?, words.next()?.strip_prefix('v')?);
        let more = words.next().unwrap_or_default();
        let (is_macro, more) = match more.strip_prefix("(proc-macro)") {
            Some(more) => (true, more.trim_start()),
            None => (false, more),
        };
        // Otherwise it is the URL of a repository or the name of a registry.
        let path = more
            .strip_prefix('(')
            .and_then(|more| more.strip_suffix(')'))
            .map(PathBuf::from)
            .filter(|path| path.is_absolute());
        Some(Self {
            library: Library {
                name: name.to_owned(),
                version: version.to_owned(),
                path,
                is_for_build: is_for_build || is_macro,
            },
            features: features.to_owned(),
        })
    }
}

/// Where the downloaded libraries in a `Cargo.lock` are from.
fn sources(lockfile: &str) -> Result<HashMap<(String, String), Vec<String>>> {
    let lockfile: toml::Table = lockfile.parse().context("cannot read a `Cargo.lock`")?;
    let packages = lockfile.get("package").and_then(toml::Value::as_array);
    let mut sources: HashMap<_, Vec<String>> = HashMap::new();
    for package in packages.into_iter().flatten() {
        let text = |key| package.get(key).and_then(toml::Value::as_str);
        if let (Some(name), Some(version), Some(source)) =
            (text("name"), text("version"), text("source"))
        {
            let key = (name.to_owned(), version.to_owned());
            sources.entry(key).or_default().push(source.to_owned());
        }
    }
    Ok(sources)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TREE: &str = "\
auth v0.1.0 (/project/auth)||
|-- derive v1.0.0 (proc-macro)|default|
|   `-- syn v2.0.1|full|
|-- shared v1.2.3+c.4|a|
|   [build-dependencies]
|   |-- cc v1.0.0|parallel|
|   |   `-- shared v1.2.3+c.4|b|
|   `-- plain v1.0.0||
`-- forked v0.3.0 (https://example.com/forked?branch=a%2Fb#1234567)|x|

search v0.1.0 (/project/search)||
|-- only_search v1.0.0|y|
|   `-- shared v1.2.3+c.4|a,c|
`-- shared v1.2.3+c.4|a,c| (*)
";

    const LOCKFILE: &str = r#"
        [[package]]
        name = "shared"
        version = "1.2.3+c.4"
        source = "registry+https://github.com/rust-lang/crates.io-index"
        [[package]]
        name = "cc"
        version = "1.0.0"
        source = "sparse+https://example.com/index/"
        [[package]]
        name = "syn"
        version = "2.0.1"
        source = "registry+https://github.com/rust-lang/crates.io-index"
        [[package]]
        name = "forked"
        version = "0.3.0"
        source = "git+https://example.com/forked?branch=a%2Fb#1234567890"
    "#;

    #[test]
    fn a_program_names_its_libraries_with_the_features_of_the_project() {
        let mut libraries = Libraries::parse(TREE).unwrap();
        libraries.sources = sources(LOCKFILE).unwrap();
        let roots = HashSet::from(["auth".to_owned()]);
        let (normal, build) = libraries.with_features(&roots, Path::new("/project"));
        // `c` is from `search`. `b` is only for build scripts, where Cargo
        // compiles the library again. `derive` is not in the lockfile.
        let expected = toml::toml! {
            [shared_1_2_3_c_4]
            package = "shared"
            version = "=1.2.3"
            default-features = false
            features = ["a", "c"]
            [forked_0_3_0]
            package = "forked"
            version = "=0.3.0"
            git = "https://example.com/forked"
            branch = "a/b"
            default-features = false
            features = ["x"]
        };
        assert_eq!(normal, expected);
        let expected = toml::toml! {
            [shared_1_2_3_c_4]
            package = "shared"
            version = "=1.2.3"
            default-features = false
            features = ["b"]
            [cc_1_0_0]
            package = "cc"
            registry-index = "sparse+https://example.com/index/"
            version = "=1.0.0"
            default-features = false
            features = ["parallel"]
            [syn_2_0_1]
            package = "syn"
            version = "=2.0.1"
            default-features = false
            features = ["full"]
        };
        assert_eq!(build, expected);
    }
}
