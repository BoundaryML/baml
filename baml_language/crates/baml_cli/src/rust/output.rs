//! What Cargo prints while it compiles, and what that means for the linker.

use std::{
    collections::HashSet,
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

/// Runs Cargo and shows how far it is. It has to be a command with
/// `--message-format=json-render-diagnostics`.
pub(super) fn run_with_progress(
    mut command: Command,
    reporter: &Reporter,
) -> std::io::Result<Output> {
    // Only Cargo's progress bar says how many steps there are. Cargo leaves it
    // out when its output is not a terminal, and then needs a width too. The
    // width is for the names after the bar.
    let mut child = command
        .env("CARGO_TERM_PROGRESS_WHEN", "always")
        .env("CARGO_TERM_PROGRESS_WIDTH", "500")
        .env("CARGO_TERM_PROGRESS_TERM_INTEGRATION", "false")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");

    let spinner = spinner();
    let progress = Mutex::new(Progress::default());
    let update = |change: &dyn Fn(&mut Progress)| {
        let mut progress = progress.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut progress);
        spinner.set_message(progress.message());
    };
    let (stdout, stderr) = std::thread::scope(|scope| {
        let (done, is_done) = mpsc::channel::<()>();
        let (progress, spinner) = (&progress, &spinner);
        // Cargo prints nothing while the same crates compile.
        scope.spawn(move || {
            while is_done.recv_timeout(Duration::from_secs(1)) == Err(RecvTimeoutError::Timeout) {
                let mut progress = progress.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(line) = progress.line(Instant::now()) {
                    // Agents get this too: they may watch a build that they
                    // started in the background.
                    spinner.suspend(|| reporter.status("Compiling", line));
                }
            }
        });
        let stdout = scope.spawn(move || {
            let mut all = Vec::new();
            // What is missing after an error shows in the exit status.
            let _ = stdout.read_to_end(&mut all);
            all
        });
        let stderr = read_lines(stderr, |line| {
            if is_waiting(line) {
                spinner.suspend(|| reporter.status("Waiting", "for another baml build to finish"));
            }
            update(&|progress| progress.read(line, Instant::now()));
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

/// Gives each line to `each`, and returns them without those that the next one
/// replaces in a terminal, such as a progress bar. These end in a lone `\r`.
fn read_lines(source: impl Read, mut each: impl FnMut(&str)) -> Vec<u8> {
    let mut reader = BufReader::new(source);
    let mut all = Vec::new();
    let mut line = Vec::new();
    loop {
        // What is missing after an error shows in the exit status.
        let buffer = reader.fill_buf().unwrap_or_default();
        let Some(&next) = buffer.first() else {
            if !line.is_empty() && !line.ends_with(b"\r") {
                each(&String::from_utf8_lossy(&line));
                all.append(&mut line);
            }
            return all;
        };
        if line.ends_with(b"\r") && next != b'\n' {
            line.clear();
        }
        let end = buffer.iter().position(|byte| matches!(byte, b'\r' | b'\n'));
        let length = end.map_or(buffer.len(), |end| end + 1);
        line.extend_from_slice(&buffer[..length]);
        reader.consume(length);
        if line.ends_with(b"\r") {
            each(&String::from_utf8_lossy(&line));
        } else if line.ends_with(b"\n") {
            if !line.ends_with(b"\r\n") {
                each(&String::from_utf8_lossy(&line));
            }
            all.append(&mut line);
        }
    }
}

/// When a build first says how far it is. The next line comes after twice that
/// time, and so on, so that a long build does not fill a log.
const FIRST_LINE: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Progress {
    /// What Cargo does before it compiles.
    phase: String,
    compiling: Option<Compiling>,
}

struct Compiling {
    since: Instant,
    next_line: Duration,
    /// A step is a crate, or compiling or running a `build.rs`.
    done: usize,
    total: usize,
    /// The crates that compile now. The first has been at it for longest.
    running: Vec<String>,
}

impl Progress {
    fn read(&mut self, line: &str, now: Instant) {
        let line = line.trim();
        if let Some((done, total, running)) = read_bar(line) {
            let compiling = self.compiling.get_or_insert_with(|| Compiling {
                since: now,
                next_line: FIRST_LINE,
                done,
                total,
                running: Vec::new(),
            });
            (compiling.done, compiling.total) = (done, total);
            // Cargo names them in any order.
            compiling
                .running
                .retain(|krate| running.contains(&krate.as_str()));
            for krate in running {
                if !compiling.running.iter().any(|known| known == krate) {
                    compiling.running.push(krate.to_owned());
                }
            }
        } else if ["Updating ", "Locking ", "Downloading ", "Downloaded "]
            .iter()
            .any(|phase| line.starts_with(phase))
        {
            line.clone_into(&mut self.phase);
        }
    }

    /// A line that stays, if it is time for one.
    fn line(&mut self, now: Instant) -> Option<String> {
        let compiling = self.compiling.as_mut()?;
        let time = now.duration_since(compiling.since);
        if time < compiling.next_line {
            return None;
        }
        compiling.next_line *= 2;
        let now = match compiling.running.as_slice() {
            [] => String::new(),
            running => format!(" (now {})", few(running)),
        };
        Some(format!(
            "Rust: {} of {} steps done after {}s{now}",
            compiling.done,
            compiling.total,
            time.as_secs()
        ))
    }

    fn message(&self) -> String {
        match &self.compiling {
            None => format!("cargo {}", self.phase),
            Some(Compiling {
                done,
                total,
                running,
                ..
            }) => format!("cargo [{done}/{total}] {}", few(running)),
        }
    }
}

/// Reads `Building [===>   ] 3/26: serde, ring(build.rs), ring(build)`.
fn read_bar(line: &str) -> Option<(usize, usize, Vec<&str>)> {
    let (_, steps) = line.strip_prefix("Building [")?.split_once("] ")?;
    let (count, names) = steps.split_once(':').unwrap_or((steps, ""));
    let (done, total) = count.split_once('/')?;
    let names = names
        .split(',')
        .map(|name| name.split('(').next().unwrap_or_default().trim())
        .filter(|name| !name.is_empty())
        .collect();
    Some((done.parse().ok()?, total.trim().parse().ok()?, names))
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
    fn a_long_build_says_how_far_it_is() {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut progress = Progress::default();
        assert_eq!(progress.line(after(0)), None);
        progress.read("    Building [>   ] 1/9: ring(build.rs), serde   \r", start);
        assert_eq!(progress.message(), "cargo [1/9] ring, serde");
        assert_eq!(progress.line(after(9)), None);
        progress.read("    Building [=>  ] 4/9: a, b, c, ring(build)\r", after(9));
        assert_eq!(
            progress.line(after(10)).unwrap(),
            "Rust: 4 of 9 steps done after 10s (now ring, a, b and 1 more)"
        );
        assert_eq!(progress.line(after(19)), None);
        progress.read("    Building [===>] 8/9: ring\r", after(19));
        assert_eq!(
            progress.line(after(20)).unwrap(),
            "Rust: 8 of 9 steps done after 20s (now ring)"
        );
        assert_eq!(progress.line(after(39)), None);
        assert!(progress.line(after(40)).is_some());
    }

    #[test]
    fn errors_do_not_have_the_progress_bar() {
        let source = "   Compiling a v1.0.0\n    Building [> ] 0/2: a  \r    \
                      Building [=>] 1/2: b  \rerror: no\r\n  --> b.rs\nend";
        let mut lines = Vec::new();
        // One byte at a time, as a slow pipe would give them.
        let slow = source
            .as_bytes()
            .chunks(1)
            .fold(Box::new(std::io::empty()) as Box<dyn Read>, |all, byte| {
                Box::new(all.chain(byte))
            });
        let kept = read_lines(slow, |line| lines.push(line.trim().to_owned()));
        assert_eq!(
            String::from_utf8(kept).unwrap(),
            "   Compiling a v1.0.0\nerror: no\r\n  --> b.rs\nend"
        );
        assert_eq!(
            lines,
            [
                "Compiling a v1.0.0",
                "Building [> ] 0/2: a",
                "Building [=>] 1/2: b",
                "error: no",
                "--> b.rs",
                "end"
            ]
        );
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
