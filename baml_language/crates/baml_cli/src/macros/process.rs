//! Runs the program of a macro, and answers what it asks.

use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    time::Duration,
};

use baml_macros::Answers;

/// The line that the program prints before its answer. A macro can print too.
const MARKER: &str = "\n@@baml-macro-answer@@\n";

/// What a line starts with that asks for a syntax tree. Then come a number and the
/// question.
const PARSE: &str = "@@baml-macro-parse@@";

/// What a line starts with that is an answer to send again, since another task of
/// the program got it.
const AGAIN: &str = "@@baml-macro-again@@";

/// The line that answers `line` of the program, or `None` when it asks nothing.
fn reply(line: &[u8]) -> Option<String> {
    let line = std::str::from_utf8(line).ok()?;
    if let Some(answer) = line.strip_prefix(AGAIN) {
        return Some(answer.to_string());
    }
    let (id, question) = line.strip_prefix(PARSE)?.split_once(' ')?;
    Some(format!("{id} {}\n", baml_macros::answer_question(question)))
}

/// Starts the program at `program` in `folder`.
pub(super) fn start(program: &Path, folder: &Path) -> std::io::Result<Child> {
    // The path is looked up in `folder` otherwise.
    let mut command = Command::new(std::path::absolute(program)?);
    // The files of a database do not have to be on disk.
    if folder.is_dir() {
        command.current_dir(dunce::simplified(folder));
    }
    command
        .env("BAML_LOG_STREAM", "stderr")
        .env("BAML_TELEMETRY", "off")
        .env("BAML_MACRO", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
}

/// Runs `child` on `requests`, until it ends or `is_cancelled`.
pub(super) fn run(
    child: &mut Child,
    requests: &str,
    is_cancelled: &AtomicBool,
) -> Result<Answers, String> {
    let (Some(mut stdin), Some(stdout), Some(mut stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        unreachable!("all three are piped");
    };
    // A pipe holds little, so each has a thread. The threads end with the child.
    // The input is closed when nothing can ask any more.
    let (to_child, lines) = mpsc::channel::<String>();
    let _ = to_child.send(format!("{requests}\n"));
    std::thread::spawn(move || {
        for line in lines {
            // A child that ends early closes the pipe, and its exit says why.
            if stdin.write_all(line.as_bytes()).is_err() {
                break;
            }
        }
    });
    let errors = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = stderr.read_to_end(&mut text);
        String::from_utf8_lossy(&text).into_owned()
    });
    let (done, output) = mpsc::channel();
    std::thread::spawn(move || {
        let mut stdout = BufReader::new(stdout);
        let mut text = Vec::new();
        loop {
            let start = text.len();
            if !matches!(stdout.read_until(b'\n', &mut text), Ok(1..)) {
                break;
            }
            if let Some(answer) = reply(&text[start..]) {
                // With the line break that the program puts before it.
                text.truncate(start.saturating_sub(1));
                let _ = to_child.send(answer);
            }
        }
        let _ = done.send(String::from_utf8_lossy(&text).into_owned());
    });
    // A macro can take as long as it needs, as in Rust.
    let output = loop {
        match output.recv_timeout(Duration::from_millis(50)) {
            Ok(output) => break output,
            Err(RecvTimeoutError::Timeout) if !is_cancelled.load(Ordering::Relaxed) => {}
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("it was stopped".to_string());
            }
        }
    };
    let status = child
        .wait()
        .map_err(|error| format!("cannot wait for it: {error}"))?;
    let errors = errors.join().unwrap_or_default();
    // JSON has no line break in a string, so the last one is not in the answer.
    let Some((printed, answer)) = output.rsplit_once(MARKER) else {
        let errors = errors.trim();
        return Err(if errors.is_empty() {
            format!("it stopped ({status})")
        } else {
            format!("it stopped ({status}): {errors}")
        });
    };
    for text in [printed, &errors] {
        if !text.trim().is_empty() {
            #[allow(clippy::print_stderr)]
            {
                eprintln!("{}", text.trim_end());
            }
        }
    }
    // What it prints after the answer is not part of it.
    Answers::read(answer.lines().next().unwrap_or_default())
}
