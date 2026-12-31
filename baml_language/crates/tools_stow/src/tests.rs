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
        members: vec!["crates/*".into()],
        shared: BTreeSet::new(),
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
    let check = |name| check_name(name, &all, &patterns);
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
    nested.members.push("crates/web/*".into());
    assert_eq!(
        messages(&nested, "names = ['app_*']\nrenamed = { web = 'app_web' }"),
        [""; 0]
    );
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
fn unused_workspace_dependencies() {
    let mut workspace = workspace(&[("app_core", &[(None, "anyhow", Some("oops"))])]);
    workspace.shared = ["app_core", "oops", "serde"].map(String::from).into();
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
