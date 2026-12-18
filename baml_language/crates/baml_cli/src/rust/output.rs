//! What Cargo prints while it compiles, and what that means for the linker.

use std::{
    collections::HashSet,
    fmt,
    io::{BufRead, BufReader, Read},
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::{
        Mutex, PoisonError,
        mpsc::{self, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

use anyhow::{Result, bail};
use baml_db::few;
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
    // The change returns a line that stays, for logs and for whoever watches
    // without the spinner.
    let show = |change: &dyn Fn(&mut Progress) -> Option<(&'static str, String)>| {
        let mut progress = progress.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((verb, line)) = change(&mut progress) {
            spinner.suspend(|| reporter.spin(verb, line));
        }
        spinner.set_message(progress.message(Instant::now()));
    };
    let (stdout, stderr) = std::thread::scope(|scope| {
        let (done, is_done) = mpsc::channel::<()>();
        scope.spawn(move || {
            while is_done.recv_timeout(Duration::from_secs(1)) == Err(RecvTimeoutError::Timeout) {
                show(&|progress| Some(("Compiling", progress.slow(Instant::now())?)));
            }
        });
        let stdout = scope.spawn(|| {
            read_lines(stdout, |line| {
                if let Some(Message::Artifact {
                    package_id,
                    target,
                    fresh,
                    ..
                }) = Message::parse(line)
                    && !target.is_build_script()
                {
                    show(&|progress| {
                        let line = progress.finished(&package_id, fresh, Instant::now())?;
                        Some(("Compiled", line))
                    });
                }
            })
        });
        let stderr = read_lines(stderr, |line| {
            if is_waiting(line) {
                spinner.suspend(|| reporter.spin("Waiting", "for another baml build to finish"));
            }
            show(&|progress| {
                progress.started(line, Instant::now());
                None
            });
        });
        drop(done);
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

/// How long a crate compiles before a line says so. The next one comes after
/// twice that time, and so on.
const SLOW: Duration = Duration::from_secs(10);

/// A crate that Cargo has started.
struct Running {
    name: String,
    /// Such as `1.0.228`.
    version: String,
    since: Instant,
    /// When to say that it still compiles.
    next_line: Duration,
}

impl fmt::Display for Running {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} v{}", self.name, self.version)
    }
}

#[derive(Default)]
struct Progress {
    running: Vec<Running>,
    finished: usize,
    /// What Cargo does before it compiles.
    phase: String,
}

impl Progress {
    /// Reads a line such as `   Compiling serde v1.0.228`.
    fn started(&mut self, line: &str, now: Instant) {
        let line = line.trim();
        if let Some(krate) = line.strip_prefix("Compiling ") {
            let mut words = krate.split_whitespace();
            let name = words.next().unwrap_or_default().to_owned();
            let version = words.next().unwrap_or_default();
            self.running.push(Running {
                name,
                version: version.trim_start_matches('v').to_owned(),
                since: now,
                next_line: SLOW,
            });
        } else if ["Updating ", "Locking ", "Downloading ", "Downloaded "]
            .iter()
            .any(|phase| line.starts_with(phase))
        {
            line.clone_into(&mut self.phase);
        }
    }

    /// Returns what to say about it if it was slow.
    fn finished(&mut self, package_id: &str, fresh: bool, now: Instant) -> Option<String> {
        self.finished += usize::from(!fresh);
        let (name, version) = name_and_version(package_id)?;
        let position = self
            .running
            .iter()
            .position(|krate| krate.name == name && krate.version == version)?;
        let krate = self.running.remove(position);
        let time = now.duration_since(krate.since);
        (time >= SLOW).then(|| format!("{krate} in {}s", time.as_secs()))
    }

    /// The crates that have become slow, or still are after the last line.
    fn slow(&mut self, now: Instant) -> Option<String> {
        let mut slow = Vec::new();
        for krate in &mut self.running {
            let time = now.duration_since(krate.since);
            if time >= krate.next_line {
                krate.next_line *= 2;
                slow.push(format!("{krate} ({}s so far)", time.as_secs()));
            }
        }
        (!slow.is_empty()).then(|| few(&slow).to_string())
    }

    fn message(&self, now: Instant) -> String {
        if self.running.is_empty() {
            return format!("cargo {}", self.phase);
        }
        // The oldest is first, so this is what the build waits for.
        let running: Vec<String> = self
            .running
            .iter()
            .map(|krate| match now.duration_since(krate.since) {
                time if time >= SLOW => format!("{krate} ({}s)", time.as_secs()),
                _ => krate.to_string(),
            })
            .collect();
        format!("cargo [{} built] {}", self.finished, few(&running))
    }
}

/// From Cargo's id of a package: `registry+https://…#serde@1.0.228`, or
/// `path+file:///…/auth#0.0.0` if the folder has the name of the package.
fn name_and_version(package_id: &str) -> Option<(&str, &str)> {
    let (source, package) = package_id.rsplit_once('#')?;
    package.split_once('@').or_else(|| {
        let folder = source.split('?').next()?.rsplit('/').next()?;
        Some((folder, package))
    })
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
    /// How many crates were compiled now and not before.
    pub(super) new_crates: usize,
}

impl Compiled {
    /// Reads the output of `cargo rustc -- --print=native-static-libs` for the
    /// static library `program`.
    pub(super) fn read(output: &Output, program: &str) -> Result<Self> {
        let mut link = ExtraLinkInputs::default();
        let mut new_crates = 0;
        let mut seen = HashSet::new();
        let stdout = String::from_utf8_lossy(&output.stdout);
        for message in stdout.lines().filter_map(Message::parse) {
            match message {
                Message::Artifact {
                    target, filenames, ..
                } if target.name == program => {
                    let is_library = |file: &PathBuf| {
                        file.extension()
                            .is_some_and(|kind| kind == "a" || kind == "lib")
                    };
                    link.archives.extend(filenames.into_iter().find(is_library));
                }
                Message::Artifact { fresh, .. } => new_crates += usize::from(!fresh),
                Message::BuildScript { linked_paths } => {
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
        Ok(Self { link, new_crates })
    }
}

/// A line that Cargo prints with `--message-format=json-render-diagnostics`.
#[derive(serde::Deserialize)]
#[serde(tag = "reason")]
enum Message {
    #[serde(rename = "compiler-artifact")]
    Artifact {
        package_id: String,
        fresh: bool,
        target: Target,
        filenames: Vec<PathBuf>,
    },
    #[serde(rename = "build-script-executed")]
    BuildScript { linked_paths: Vec<String> },
    #[serde(other)]
    Other,
}

#[derive(serde::Deserialize)]
struct Target {
    name: String,
    kind: Vec<String>,
}

impl Target {
    /// It is compiled before its crate.
    fn is_build_script(&self) -> bool {
        self.kind.iter().any(|kind| kind == "custom-build")
    }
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
    fn slow_crates_are_named() {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut progress = Progress::default();
        // The library of `md-5` is called `md5`.
        progress.started("   Compiling md-5 v0.10.6\n", start);
        progress.started("   Compiling auth v0.0.0 (/shop/packages/auth)\n", start);
        progress.started("   Compiling quick v1.0.0\n", after(8));
        assert_eq!(progress.slow(after(9)), None);
        assert_eq!(
            progress.slow(after(10)).unwrap(),
            "md-5 v0.10.6 (10s so far), auth v0.0.0 (10s so far)"
        );
        assert_eq!(progress.slow(after(11)), None);
        assert_eq!(
            progress.message(after(12)),
            "cargo [0 built] md-5 v0.10.6 (12s), auth v0.0.0 (12s), quick v1.0.0"
        );

        let registry = "registry+https://github.com/rust-lang/crates.io-index";
        let quick = format!("{registry}#quick@1.0.0");
        assert_eq!(progress.finished(&quick, false, after(13)), None);
        let md5 = format!("{registry}#md-5@0.10.6");
        let line = progress.finished(&md5, false, after(14)).unwrap();
        assert_eq!(line, "md-5 v0.10.6 in 14s");
        assert_eq!(
            progress.slow(after(20)).unwrap(),
            "auth v0.0.0 (20s so far)"
        );
        let auth = "path+file:///shop/packages/auth#0.0.0";
        let line = progress.finished(auth, false, after(21)).unwrap();
        assert_eq!(line, "auth v0.0.0 in 21s");
        assert_eq!(progress.slow(after(100)), None);
    }

    #[test]
    fn the_output_of_cargo_says_what_to_link() {
        let stdout = r#"
{"reason":"build-script-executed","linked_paths":["native=/opt/lib","framework=/Frameworks","dependency=/deps","native=/opt/lib"]}
{"reason":"compiler-artifact","package_id":"r#regex@1.0.0","fresh":false,"target":{"name":"regex","kind":["lib"]},"filenames":["/t/libregex.rlib"]}
{"reason":"compiler-artifact","package_id":"r#serde@1.0.0","fresh":true,"target":{"name":"serde","kind":["lib"]},"filenames":["/t/libserde.rlib"]}
{"reason":"compiler-artifact","package_id":"r#program_1@1.0.0","fresh":false,"target":{"name":"program_1","kind":["lib"]},"filenames":["/t/libprogram_1.a"]}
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
