use super::*;

fn names<'a>(names: &[&'a str]) -> BTreeSet<&'a str> {
    names.iter().copied().collect()
}

/// (kind, name, rename)
type Dep<'a> = (Option<&'a str>, &'a str, Option<&'a str>);

/// A workspace of `crates/<name>` crates, each with its
/// dependencies.
fn workspace(crates: &[(&str, &[Dep<'_>])]) -> Workspace {
    let package = |(name, deps): &(&str, &[Dep<'_>])| Package {
        name: (*name).into(),
        manifest_path: format!("/w/crates/{name}/Cargo.toml"),
        dependencies: deps
            .iter()
            .map(|(kind, name, rename)| Dependency {
                name: (*name).into(),
                rename: rename.map(Into::into),
                kind: kind.map(Into::into),
            })
            .collect(),
    };
    Workspace {
        metadata: Metadata {
            workspace_root: "/w".into(),
            packages: crates.iter().map(package).collect(),
        },
        members: vec![Pattern::new("crates/*").unwrap()],
        shared: BTreeMap::new(),
    }
}

fn messages(workspace: &Workspace, config: &str) -> Vec<String> {
    let config = toml_edit::de::from_str(config).unwrap();
    let problems = lint(workspace, &config).into_iter();
    problems
        .map(|(file, message)| format!("{file}: {message}"))
        .collect()
}

#[test]
fn globs() {
    let any = |pattern, text| glob(pattern, text, |_| true);
    assert!(any("a_*", "a_") && any("a_*", "a_b_c") && any("*_cli", "x_cli") && any("*b*", "abc"));
    assert!(any("a*c*e", "abcde") && any("*aab", "aaab"));
    assert!(!any("a", "ab") && !any("a_*", "b_a_") && !any("ab*ba", "aba"));
    let word = |pattern, text| glob(pattern, text, |c| c.is_ascii_lowercase());
    assert!(word("a_*", "a_b") && !word("a_*", "a_b_c") && !word("a_*", "a_b2"));
}

#[test]
fn crate_names() {
    let all = names(&["app_core", "app_db_types"]);
    let patterns = ["app_*", "app_db_*", "app_tests"].map(String::from);
    let check = |name| check_name(name, false, &all, &patterns);
    for good in [
        "app_core",
        "app_db_sql",
        "app_core_types",
        "app_db_sql_types",
        "app_core_tests",
        "app_tests",
    ] {
        assert_eq!(check(good), Ok(()), "{good}");
    }
    for bad in [
        "other",
        "app_web_core",
        "app_core2",
        "app_web_core_types",
        "app_gone_tests",
    ] {
        assert!(check(bad).is_err(), "{bad}");
    }
    let renamed = |name| check_name(name, true, &all, &patterns);
    assert!(renamed("cargo-app").is_ok() && renamed("app_core_tests").is_ok());
    assert!(renamed("app_tests").is_ok() && renamed("app_gone_tests").is_err());
}

#[test]
fn layout() {
    let mut nested = workspace(&[("app_core", &[]), ("app_web", &[])]);
    nested.metadata.packages[0].manifest_path = "/w/crates/web/app_core/Cargo.toml".into();
    nested.metadata.packages[1].manifest_path = "/w/crates/web/Cargo.toml".into();
    assert_eq!(
        messages(&nested, "names = ['app_*']"),
        [
            "crates/web/app_core/Cargo.toml: nested crate: no `members` entry covers `crates/web/app_core`; move it next to the others",
            "crates/web/Cargo.toml: crate `app_web` is in folder `web`; the names must be equal",
        ]
    );
    nested
        .members
        .push(Pattern::new("crates/web/app_cor?").unwrap());
    assert_eq!(
        messages(&nested, "names = ['app_*']\nrenamed = { web = 'app_web' }"),
        [""; 0]
    );
}

#[test]
fn member_patterns() {
    for member in ["crates/*", "./crates/*", "crates/*/", "crates//./*"] {
        assert_eq!(member_pattern(member).unwrap().as_str(), "crates/*");
    }
    let absolute = workspace(&[]).metadata.relative("/w/crates/*");
    assert_eq!(absolute, "crates/*");
}

#[test]
fn rules_see_through_renames_and_respect_kinds() {
    let workspace = workspace(&[
        ("app_cli", &[(None, "anyhow", None)]),
        ("app_core", &[(None, "anyhow", Some("oops"))]),
        ("app_db", &[(Some("dev"), "anyhow", None)]),
        ("app_core_tests", &[(None, "anyhow", None)]),
    ]);
    let config = |rule| format!("names = ['app_*']\n[[rules]]\ndeps = ['any*']\n{rule}");
    assert_eq!(
        messages(
            &workspace,
            &config("allow = ['*_cli']\nallow_dev = ['*']\nreason = 'No.'")
        ),
        ["crates/app_core/Cargo.toml: `app_core` may not depend on `anyhow`. No."]
    );
    assert_eq!(
        messages(
            &workspace,
            &config("crates = ['*', '!app_core']\nallow = ['app_cli', 'app_gone']")
        ),
        [
            "crates/app_db/Cargo.toml: `app_db` may not depend on `anyhow`.",
            "stow.toml: `app_gone` is allowed to use `any*` but does not",
        ]
    );
}

#[test]
fn unused_allowances() {
    let workspace = workspace(&[
        ("app_cli", &[(None, "anyhow", None)]),
        ("app_core", &[]),
        ("app_db", &[(Some("dev"), "anyhow", None)]),
        ("app_db_tests", &[(None, "anyhow", None)]),
    ]);
    let config = "names = ['app_*']\n[[rules]]\ndeps = ['anyhow']\n\
        allow = ['app_c*', '!app_core', 'app_db_tests']\nallow_dev = ['app_cli', 'app_db']";
    assert_eq!(
        messages(&workspace, config),
        [
            "stow.toml: `app_db_tests` is allowed to use `anyhow` but does not",
            "stow.toml: `app_cli` is allowed to use `anyhow` but does not",
        ]
    );
}

#[test]
fn excluded_crates_do_not_use_an_allowance() {
    let workspace = workspace(&[("app_core", &[(Some("dev"), "anyhow", None)])]);
    let config = "names = ['app_*']\n[[rules]]\ndeps = ['anyhow']\n\
        allow = ['app_c*', '!app_core']\nallow_dev = ['*']";
    assert_eq!(
        messages(&workspace, config),
        ["stow.toml: `app_c*` is allowed to use `anyhow` but does not"]
    );
}

#[test]
fn aliased_crates_are_internal() {
    let mut workspace = workspace(&[("app_core", &[])]);
    workspace.shared = [("core", "app_core"), ("anyhow", "anyhow")]
        .map(|(key, package)| (key.into(), package.into()))
        .into();
    assert_eq!(workspace.crate_keys(), names(&["app_core", "core"]));
}

#[test]
fn unused_workspace_dependencies() {
    let mut workspace = workspace(&[("app_core", &[(None, "anyhow", Some("oops"))])]);
    workspace.shared = ["app_core", "oops", "serde"]
        .map(|key| (key.into(), key.into()))
        .into();
    assert_eq!(
        messages(&workspace, "names = ['app_*']"),
        ["Cargo.toml: no crate uses workspace dependency `serde`"]
    );
}

#[test]
fn unknown_configuration_keys_are_errors() {
    let config = "names = []\n[[rules]]\ndeps = ['a']\nallowed = ['b']";
    assert!(toml_edit::de::from_str::<Config>(config).is_err());
}

#[test]
fn manifests() {
    let manifest = r#"
[dependencies]
serde = { workspace = true }
app_core.workspace = true
bytes = { workspace = true }
url = { workspace = true }

[target.'cfg(unix)'.dev-dependencies]
libc = "0.2"
"#;
    assert_eq!(
        check_manifest(manifest, &names(&["app_core"])).unwrap(),
        [
            "[dependencies] `app_core` must come before `serde`",
            "[dependencies] `bytes` must come before `serde`",
            "[target.'cfg(unix)'.dev-dependencies] `libc` must be `{ workspace = true }`",
        ]
    );
}
