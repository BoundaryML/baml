use std::{
    collections::HashSet,
    io::{BufRead, BufReader, Read},
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::{Mutex, PoisonError},
    time::Duration,
};

use anyhow::{Result, bail};
use baml_build::native_link::{self, ExtraLinkInputs};
use indicatif::{ProgressBar, ProgressStyle};

use crate::reporter::Reporter;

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

pub(super) fn build_script_failed(stderr: &[u8]) -> bool {
    String::from_utf8_lossy(stderr).contains("failed to run custom build command")
}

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

fn read_lines(source: impl Read, mut each: impl FnMut(&str)) -> Vec<u8> {
    let mut reader = BufReader::new(source);
    let mut all = Vec::new();
    loop {
        let start = all.len();
        match reader.read_until(b'\n', &mut all) {
            Ok(1..) => each(&String::from_utf8_lossy(&all[start..])),
            Ok(0) | Err(_) => return all,
        }
    }
}

#[derive(Default)]
struct Progress {
    running: Vec<String>,
    finished: usize,
    phase: String,
}

impl Progress {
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

pub(super) struct Compiled {
    pub(super) link: ExtraLinkInputs,
    pub(super) new_crates: usize,
}

impl Compiled {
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
