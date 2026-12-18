//! What Cargo prints while it compiles, and what that means for the linker.

use std::{
    collections::HashSet,
    io::{BufRead, BufReader, Read},
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::{Arc, Mutex, PoisonError, mpsc},
    thread::JoinHandle,
    time::Duration,
};

use anyhow::{Result, bail};

use crate::native_link::{self, ExtraLinkInputs};

// ── Progress ─────────────────────────────────────────────────────────────────

/// Runs Cargo and shows which crates it compiles. It has to be a command with
/// `--message-format=json-render-diagnostics`.
pub(super) fn run_with_progress(mut command: Command) -> std::io::Result<Output> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");

    let spinner = Spinner::start();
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
        let stderr = read_lines(stderr, |line| show(&|progress| progress.started(line)));
        let stdout = stdout
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        (stdout, stderr)
    });
    let status = child.wait()?;
    drop(spinner);
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

/// A one-line spinner on stderr that redraws itself every tick and clears
/// its line when dropped. Shown only on a terminal, when progress is on.
struct Spinner {
    message: Arc<Mutex<String>>,
    /// Dropping the sender stops the ticking thread.
    ticker: Option<(mpsc::Sender<()>, JoinHandle<()>)>,
}

impl Spinner {
    /// Braille dots circling one cell.
    const FRAMES: [char; 8] = [
        '\u{2801}', '\u{2802}', '\u{2804}', '\u{2840}', '\u{2880}', '\u{2820}', '\u{2810}',
        '\u{2808}',
    ];
    const TICK: Duration = Duration::from_millis(80);

    fn start() -> Self {
        let message = Arc::new(Mutex::new(String::new()));
        let term = console::Term::stderr();
        let is_shown = crate::output::progress() && !crate::reporter::quiet() && term.is_term();
        if !is_shown {
            return Self {
                message,
                ticker: None,
            };
        }
        let (stop, stopped) = mpsc::channel::<()>();
        let shown = Arc::clone(&message);
        let painter = crate::paint::Painter::stderr();
        let thread = std::thread::spawn(move || {
            for frame in Self::FRAMES.iter().cycle() {
                let line = format!(
                    "    {} {}",
                    painter.accent(frame),
                    shown.lock().unwrap_or_else(PoisonError::into_inner)
                );
                // A line wider than the terminal wraps, and `\r` would then
                // redraw only its last row.
                let width = usize::from(term.size().1);
                let _ = term.clear_line();
                let _ = term.write_str(&console::truncate_str(&line, width, ""));
                if stopped.recv_timeout(Self::TICK) != Err(mpsc::RecvTimeoutError::Timeout) {
                    break;
                }
            }
            let _ = term.clear_line();
        });
        Self {
            message,
            ticker: Some((stop, thread)),
        }
    }

    fn set_message(&self, message: String) {
        *self.message.lock().unwrap_or_else(PoisonError::into_inner) = message;
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        if let Some((stop, thread)) = self.ticker.take() {
            drop(stop);
            let _ = thread.join();
        }
    }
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
