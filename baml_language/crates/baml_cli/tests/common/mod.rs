#![allow(dead_code)]
#![allow(unreachable_pub)]

use std::{path::PathBuf, process::Command, sync::OnceLock};

const SKILL_TEMPLATE: &str = include_str!("../../../../../skills/baml-core/SKILL.md");
const TOOLCHAIN_VERSION_PLACEHOLDER: &str = "{{BAML_TOOLCHAIN_VERSION}}";

pub fn installed_skill_content() -> String {
    SKILL_TEMPLATE.replacen(
        TOOLCHAIN_VERSION_PLACEHOLDER,
        baml_version::CANONICAL_VERSION,
        1,
    )
}

pub fn install_matching_skill(dir: &std::path::Path) {
    let skill_dir = dir.join(".agents/skills/baml-core");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(skill_dir.join("SKILL.md"), installed_skill_content()).unwrap();
}

static BUILT: OnceLock<BuiltPaths> = OnceLock::new();

#[derive(Clone, Debug)]
pub struct BuiltPaths {
    pub baml_cli: PathBuf,
    pub baml_pack_host: PathBuf,
}

pub fn baml_cli() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_baml-cli"))
}

pub fn shared_baml_home() -> PathBuf {
    let home = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("baml-cli-e2e-home");
    let config = home.join("config.toml");
    if !config.exists() {
        std::fs::create_dir_all(&home).expect("create shared BAML_HOME");
        std::fs::write(config, "[update]\nauto_check = false\n").expect("write shared config");
    }
    home
}

pub fn ensure_built() -> &'static BuiltPaths {
    BUILT.get_or_init(|| {
        let baml_cli = baml_cli();
        let bin_dir = baml_cli
            .parent()
            .expect("CARGO_BIN_EXE_baml-cli should have a parent directory")
            .to_path_buf();

        let baml_pack_host = bin_dir.join(bin_name("baml-pack-host"));
        let setup_prebuilt = std::env::var("BAML_PACK_HOST_PREBUILT").is_ok_and(|v| v == "1");
        if !setup_prebuilt {
            let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
            let mut build = Command::new(&cargo);
            build.args(["build", "-p", "baml_pack_host"]);
            if profile() == "release" {
                build.arg("--release");
            }
            let status = build.status().expect("spawn cargo build");
            assert!(
                status.success(),
                "cargo build for baml_pack_host failed — see output above",
            );
        }

        assert!(
            baml_cli.exists(),
            "baml-cli not found at {} (CARGO_BIN_EXE_baml-cli)",
            baml_cli.display()
        );
        assert!(
            baml_pack_host.exists(),
            "baml-pack-host not found at {}; nextest setup or the plain cargo-test fallback should have built it",
            baml_pack_host.display()
        );
        BuiltPaths {
            baml_cli,
            baml_pack_host,
        }
    })
}

fn bin_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

fn profile() -> String {
    if cfg!(debug_assertions) {
        "debug".to_string()
    } else {
        "release".to_string()
    }
}

pub fn write_project(dir: &std::path::Path, main_source: &str) {
    std::fs::write(dir.join("baml.toml"), "[package]\nname = \"pack_e2e\"\n").unwrap();
    let src = dir.join("baml_src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("main.baml"), main_source).unwrap();
    install_matching_skill(dir);
}

pub fn assert_no_compile_file_status(stderr: &str) {
    for line in stderr.lines() {
        assert!(
            !(line.contains("Compiling ") && line.contains(" file(s)")),
            "unexpected compile file-count status in stderr:\n{stderr}"
        );
        assert!(
            !(line.contains("Compiled ") && line.contains(" file(s)")),
            "unexpected compiled file-count status in stderr:\n{stderr}"
        );
    }
}

pub fn write_saved_login(home: &std::path::Path, endpoint: &bcs_api::Endpoint, token: &str) {
    use sha2::Digest as _;
    let file = home.join("login/cache").join(format!(
        "{}.json",
        hex::encode(sha2::Sha256::digest(endpoint.as_str().as_bytes()))
    ));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        file,
        serde_json::to_vec(&bcs_api::StoredSession {
            refresh_token: bcs_api::Secret::new(token.into()),
            caller: bcs_api::auth::Caller {
                user_id: "fixture".into(),
                email: "fixture@example.invalid".into(),
            },
        })
        .unwrap(),
    )
    .unwrap();
}

pub const GIT_LOCAL_ENV_VARS: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
];

pub fn isolate_git(command: &mut Command) -> &mut Command {
    for var in GIT_LOCAL_ENV_VARS {
        command.env_remove(var);
    }
    command
}

pub fn git(dir: &std::path::Path, args: &[&str]) {
    let status = isolate_git(&mut Command::new("git"))
        .current_dir(dir)
        .args(args)
        .env_remove("GIT_TEMPLATE_DIR")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .status()
        .expect("git runs");
    assert!(status.success(), "git {args:?} failed");
}
