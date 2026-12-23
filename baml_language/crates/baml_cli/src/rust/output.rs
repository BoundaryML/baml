//! What Cargo prints while it compiles, and what that means for the linker.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    io::{BufRead, BufReader, Read},
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::{Mutex, PoisonError},
    time::Duration,
};

use anyhow::{Result, bail};
use indicatif::{ProgressBar, ProgressStyle};

use crate::{
    native_link::{self, ExtraLinkInputs},
    reporter::Reporter,
};

// ── Progress ─────────────────────────────────────────────────────────────────

/// Runs Cargo and shows which crates it compiles. It has to be a command with
/// `--message-format=json-render-diagnostics`.
pub(super) fn run_with_progress(
    mut command: Command,
    reporter: &Reporter,
) -> std::io::Result<Output> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");

    let spinner = spinner();
    let progress = Mutex::new(Progress::default());
    let show = |change: &dyn Fn(&mut Progress)| {
        let mut progress = progress.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut progress);
        spinner.set_message(progress.message());
    };
    let (stdout, stderr) = std::thread::scope(|scope| {
        let stdout = scope.spawn(|| {
            read_lines(stdout, |line| {
                if let Some(Message::Artifact { target, fresh, .. }) = Message::parse(line) {
                    show(&|progress| progress.finished(&target.name, fresh));
                }
            })
        });
        let stderr = read_lines(stderr, |line| {
            if is_waiting(line) {
                spinner.suspend(|| reporter.spin("Waiting", "for another baml build to finish"));
            }
            show(&|progress| progress.started(line));
        });
        let stdout = stdout
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        (stdout, stderr)
    });
    let status = child.wait()?;
    spinner.finish_and_clear();
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

/// Whether Cargo stopped because of a `build.rs`, from what it printed.
pub(super) fn build_script_failed(stderr: &[u8]) -> bool {
    String::from_utf8_lossy(stderr).contains("failed to run custom build command")
}

/// Whether Cargo says in `line` that another one uses the same target folder.
/// For `.baml/rust/target/`, that is one of baml.
fn is_waiting(line: &str) -> bool {
    line.trim_start()
        .strip_prefix("Blocking waiting for file lock on ")
        .is_some_and(|what| what.contains("directory"))
}

fn spinner() -> ProgressBar {
    let is_shown =
        crate::output::progress() && !crate::reporter::quiet() && console::Term::stderr().is_term();
    if !is_shown {
        return ProgressBar::hidden();
    }
    let spinner = ProgressBar::new_spinner();
    spinner.set_style(
        ProgressStyle::with_template("    {spinner:.magenta} {msg}")
            .expect("the template is valid"),
    );
    spinner.enable_steady_tick(Duration::from_millis(80));
    spinner
}

/// Gives each line to `each`, and returns everything that was read.
fn read_lines(source: impl Read, mut each: impl FnMut(&str)) -> Vec<u8> {
    let mut reader = BufReader::new(source);
    let mut all = Vec::new();
    loop {
        let start = all.len();
        match reader.read_until(b'\n', &mut all) {
            Ok(1..) => each(&String::from_utf8_lossy(&all[start..])),
            // What is missing after an error shows in the exit status.
            Ok(0) | Err(_) => return all,
        }
    }
}

#[derive(Default)]
struct Progress {
    /// Crates such as `serde v1.0.228`.
    running: Vec<String>,
    finished: usize,
    /// What Cargo does before it compiles.
    phase: String,
}

impl Progress {
    /// Reads a line such as `   Compiling serde v1.0.228`.
    fn started(&mut self, line: &str) {
        let line = line.trim();
        if let Some(krate) = line.strip_prefix("Compiling ") {
            let name_and_version: Vec<&str> = krate.split_whitespace().take(2).collect();
            self.running.push(name_and_version.join(" "));
        } else if ["Updating ", "Locking ", "Downloading ", "Downloaded "]
            .iter()
            .any(|phase| line.starts_with(phase))
        {
            line.clone_into(&mut self.phase);
        }
    }

    fn finished(&mut self, name: &str, fresh: bool) {
        self.finished += usize::from(!fresh);
        let is_same = |krate: &String| {
            let running = krate.split(' ').next().unwrap_or_default();
            running.replace('-', "_") == name.replace('-', "_")
        };
        if let Some(position) = self.running.iter().position(is_same) {
            self.running.remove(position);
        }
    }

    fn message(&self) -> String {
        if self.running.is_empty() {
            return format!("cargo {}", self.phase);
        }
        let shown = self.running.len().min(3);
        let more = match self.running.len() - shown {
            0 => String::new(),
            more => format!(" (+{more} more)"),
        };
        format!(
            "cargo [{} built] {}{more}",
            self.finished,
            self.running[..shown].join(", ")
        )
    }
}

/// What Cargo prints before each crate or step, such as `   Compiling serde`,
/// gets lost between the errors.
pub(super) fn without_progress(stderr: &str) -> String {
    // Cargo makes its first word end in column 12. Other text can start with the
    // same words.
    let is_progress = |line: &&str| {
        line.split_at_checked(12).is_some_and(|(word, rest)| {
            rest.starts_with(' ')
                && [
                    "Adding",
                    "Blocking",
                    "Compiling",
                    "Downloaded",
                    "Downloading",
                    "Locking",
                    "Updating",
                ]
                .contains(&word.trim_start())
        })
    };
    stderr
        .lines()
        .filter(|line| !is_progress(line))
        .collect::<Vec<_>>()
        .join("\n")
}

// ── Result ───────────────────────────────────────────────────────────────────

/// The result of a successful build.
pub(super) struct Compiled {
    pub(super) link: ExtraLinkInputs,
    /// Libraries declared via `cargo:rustc-link-lib` across all executed build
    /// scripts (captured from Cargo's `build-script-executed` JSON messages).
    pub(super) linked_libs: Vec<String>,
    /// How many crates were compiled now and not before.
    pub(super) new_crates: usize,
    /// Active `.d` dep-info files emitted for each compiled non-build-script
    /// target crate name (underscored) during this Cargo invocation.
    pub(super) dep_info_files: BTreeMap<String, BTreeSet<PathBuf>>,
    /// Active `.d` dep-info files emitted for `custom-build` (`build.rs`)
    /// compilations, keyed by underscored package name so `build.rs`'s own
    /// compile-time `# env-dep:` inputs never inherit the `rustc-env` /
    /// `OUT_DIR` exemptions granted to the library it builds.
    pub(super) build_script_dep_info_files: BTreeMap<String, BTreeSet<PathBuf>>,
    /// Active `build.rs` stdout files (`output` or `run/stdout`) for each
    /// package name whose build script ran or was fresh in this Cargo invocation.
    pub(super) build_script_outputs: BTreeMap<String, BTreeSet<PathBuf>>,
    /// Exact `<crate>-<hash>` `.rlib` stems built from the pinned BAML Rust SDK
    /// (`baml_native_rt`), verified via Cargo `manifest_path` provenance.
    pub(super) sdk_rlib_stems: BTreeSet<String>,
    /// Exact `<crate>-<hash>` `.rlib` stems for every non-SDK crate compiled in
    /// this Cargo invocation (user crates and third-party dependencies).
    pub(super) non_sdk_rlib_stems: BTreeSet<String>,
}

impl Compiled {
    /// Reads the output of `cargo rustc -- --print=native-static-libs` for the
    /// static library `program`.
    pub(super) fn read(output: &Output, program: &str) -> Result<Self> {
        let mut link = ExtraLinkInputs::default();
        let mut linked_libs = Vec::new();
        let mut new_crates = 0;
        let mut seen = HashSet::new();
        let mut dep_info_files: BTreeMap<String, BTreeSet<PathBuf>> = BTreeMap::new();
        let mut build_script_dep_info_files: BTreeMap<String, BTreeSet<PathBuf>> = BTreeMap::new();
        let mut build_script_outputs: BTreeMap<String, BTreeSet<PathBuf>> = BTreeMap::new();
        let mut sdk_rlib_stems: BTreeSet<String> = BTreeSet::new();
        let mut non_sdk_rlib_stems: BTreeSet<String> = BTreeSet::new();
        let sdk_dir = super::sdk::resolve_rust_sdk()
            .ok()
            .and_then(|p| dunce::canonicalize(p).ok());
        let stdout = String::from_utf8_lossy(&output.stdout);
        for message in stdout.lines().filter_map(Message::parse) {
            match message {
                Message::Artifact {
                    package_id,
                    manifest_path,
                    target,
                    filenames,
                    fresh,
                } => {
                    let is_sdk_artifact = sdk_dir.as_ref().is_some_and(|sdk| {
                        manifest_path
                            .as_deref()
                            .and_then(|mp| dunce::canonicalize(mp).ok())
                            .is_some_and(|canon| canon.starts_with(sdk))
                    });
                    for file in &filenames {
                        if file.extension().is_some_and(|ext| ext == "rlib")
                            && let Some(stem) = file
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .and_then(|s| s.strip_prefix("lib"))
                        {
                            if is_sdk_artifact {
                                sdk_rlib_stems.insert(stem.to_owned());
                            } else {
                                non_sdk_rlib_stems.insert(stem.to_owned());
                            }
                        }
                        // Cargo emits `<stem>.d` for top-level archives (`libprog.a` -> `libprog.d`)
                        // and strips the leading `lib` prefix for dependency rlibs/dylibs
                        // (`libhelper-<hash>.rlib` -> `helper-<hash>.d`).
                        let mut dep_candidates = vec![file.with_extension("d")];
                        if let Some(stem) = file.file_stem().and_then(|s| s.to_str())
                            && let Some(stripped) = stem.strip_prefix("lib")
                        {
                            dep_candidates.push(file.with_file_name(format!("{stripped}.d")));
                        }
                        let is_custom_build = target.kind.iter().any(|k| k == "custom-build");
                        let dest = if is_custom_build {
                            &mut build_script_dep_info_files
                        } else {
                            &mut dep_info_files
                        };
                        for dep_info in dep_candidates {
                            if dep_info.is_file() {
                                if !is_custom_build {
                                    dest.entry(target.name.replace('-', "_"))
                                        .or_default()
                                        .insert(dep_info.clone());
                                }
                                if let Some(pkg) =
                                    package_id.as_deref().and_then(package_name_from_cargo_id)
                                {
                                    dest.entry(pkg.replace('-', "_"))
                                        .or_default()
                                        .insert(dep_info);
                                }
                            }
                        }
                    }
                    if target.name == program {
                        let is_library = |file: &PathBuf| {
                            file.extension()
                                .is_some_and(|kind| kind == "a" || kind == "lib")
                        };
                        link.archives.extend(filenames.into_iter().find(is_library));
                    } else {
                        new_crates += usize::from(!fresh);
                    }
                }
                Message::BuildScript {
                    package_id,
                    linked_libs: bs_libs,
                    linked_paths,
                    out_dir,
                } => {
                    linked_libs.extend(bs_libs);
                    if let Some(out_dir) = out_dir
                        && let Some(parent) = out_dir.parent()
                    {
                        let output_file = [parent.join("output"), parent.join("run/stdout")]
                            .into_iter()
                            .find(|p| p.is_file());
                        if let Some(output_file) = output_file
                            && let Some(pkg) =
                                package_id.as_deref().and_then(package_name_from_cargo_id)
                        {
                            build_script_outputs
                                .entry(pkg.replace('-', "_"))
                                .or_default()
                                .insert(output_file);
                        }
                    }
                    for path in linked_paths {
                        let (kind, folder) = path.split_once('=').unwrap_or(("all", &path));
                        if !seen.insert(path.clone()) {
                            continue;
                        }
                        match kind {
                            "framework" => link.framework_dirs.push(folder.into()),
                            "native" | "all" => link.lib_dirs.push(folder.into()),
                            // `crate` and `dependency` are for Rust libraries.
                            _ => {}
                        }
                    }
                }
                Message::Other => {}
            }
        }
        // Cargo repeats this note when there was nothing to compile.
        let stderr = String::from_utf8_lossy(&output.stderr);
        for line in stderr.lines() {
            if let Some((_, libraries)) = line.split_once("native-static-libs:") {
                let libraries = native_link::parse_native_static_libs(libraries);
                link.native_static_libs.extend(libraries);
            }
        }
        if link.archives.is_empty() {
            bail!("Cargo finished, but did not say where the compiled library is");
        }
        Ok(Self {
            link,
            linked_libs,
            new_crates,
            dep_info_files,
            build_script_dep_info_files,
            build_script_outputs,
            sdk_rlib_stems,
            non_sdk_rlib_stems,
        })
    }
}

/// Extract the Cargo package name from either a Cargo 1.77+ PackageIdSpec
/// (`"path+file:///path/to/pkg#my-pkg@0.1.0"`, `"path+file:///path/to/my-pkg#0.1.0"`)
/// or legacy format (`"my-pkg 0.1.0 (path+file:///...)"`).
fn package_name_from_cargo_id(id: &str) -> Option<&str> {
    if let Some((prefix, fragment)) = id.split_once('#') {
        if let Some((name, _version)) = fragment.split_once('@')
            && !name.is_empty()
        {
            return Some(name);
        }
        return prefix.rsplit('/').find(|seg| !seg.is_empty());
    }
    id.split_whitespace().next().filter(|s| !s.is_empty())
}

/// A line that Cargo prints with `--message-format=json-render-diagnostics`.
#[derive(serde::Deserialize)]
#[serde(tag = "reason")]
enum Message {
    #[serde(rename = "compiler-artifact")]
    Artifact {
        #[serde(default)]
        package_id: Option<String>,
        #[serde(default)]
        manifest_path: Option<PathBuf>,
        fresh: bool,
        target: Target,
        filenames: Vec<PathBuf>,
    },
    #[serde(rename = "build-script-executed")]
    BuildScript {
        #[serde(default)]
        package_id: Option<String>,
        #[serde(default)]
        linked_libs: Vec<String>,
        linked_paths: Vec<String>,
        #[serde(default)]
        out_dir: Option<PathBuf>,
    },
    #[serde(other)]
    Other,
}

#[derive(serde::Deserialize)]
struct Target {
    name: String,
    #[serde(default)]
    kind: Vec<String>,
}

impl Message {
    /// `None` for something that a build script or compiler plugin printed.
    fn parse(line: &str) -> Option<Self> {
        serde_json::from_str(line).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_another_build_is_waited_for() {
        assert!(is_waiting(
            "    Blocking waiting for file lock on build directory\n"
        ));
        assert!(!is_waiting(
            "    Blocking waiting for file lock on package cache\n"
        ));
        assert!(!is_waiting("   Compiling serde v1.0.228\n"));
    }

    #[test]
    fn the_output_of_cargo_says_what_to_link() {
        let stdout = r#"
{"reason":"build-script-executed","linked_paths":["native=/opt/lib","framework=/Frameworks","dependency=/deps","native=/opt/lib"]}
{"reason":"compiler-artifact","fresh":false,"target":{"name":"regex"},"filenames":["/t/libregex.rlib"]}
{"reason":"compiler-artifact","fresh":true,"target":{"name":"serde"},"filenames":["/t/libserde.rlib"]}
{"reason":"compiler-artifact","fresh":false,"target":{"name":"program_1"},"filenames":["/t/libprogram_1.a"]}
{"reason":"build-finished","success":true}
"#;
        let stderr = "note: native-static-libs: -framework Security -liconv \"C:\\Program Files\\foo.lib\"\n";
        let output = Output {
            status: std::process::ExitStatus::default(),
            stdout: stdout.into(),
            stderr: stderr.into(),
        };
        let compiled = Compiled::read(&output, "program_1").unwrap();
        assert_eq!(compiled.new_crates, 1);
        assert_eq!(compiled.link.archives, [PathBuf::from("/t/libprogram_1.a")]);
        assert_eq!(compiled.link.lib_dirs, [PathBuf::from("/opt/lib")]);
        assert_eq!(compiled.link.framework_dirs, [PathBuf::from("/Frameworks")]);
        assert_eq!(
            compiled.link.native_static_libs,
            [
                "-framework",
                "Security",
                "-liconv",
                r"C:\Program Files\foo.lib"
            ]
        );
        assert!(Compiled::read(&output, "program_2").is_err());
    }
}
