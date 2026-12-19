use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Output},
};

pub fn manifest_dir() -> PathBuf {
    crate::__check_setup_ran("SDK_TEST_CSHARP_SETUP");
    PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is not set"))
}

pub fn run_project(project: &Path, arguments: &[&str]) -> Output {
    crate::run_command(
        Command::new("dotnet")
            .args(["run", "--no-build", "--project"])
            .arg(project)
            .args(["--configuration", "Debug"])
            .args(arguments),
        &project.display().to_string(),
    )
}
