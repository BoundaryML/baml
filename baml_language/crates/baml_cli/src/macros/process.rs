//! Runs the program of a macro, and answers what it asks.

use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

use baml_macros::Answers;

// A macro can print too, so each line for this command starts with one of these. The
// program puts a line break before it.

/// Then comes the answer to the next request.
const ANSWER: &str = "@@baml-macro-answer@@";

/// All requests have an answer.
const END: &str = "@@baml-macro-end@@";

/// It asks for a syntax tree. Then come a number and the question.
const PARSE: &str = "@@baml-macro-parse@@";

/// Then comes an answer to send again, since another task of the program got it.
const AGAIN: &str = "@@baml-macro-again@@";

/// What stands in the errors after those of each request that has an answer.
const NEXT: &str = "\n@@baml-macro-next@@\n";

/// How often a program that says nothing is looked after.
const POLL: Duration = Duration::from_millis(50);

/// How long the last output of a program that has ended can take to arrive.
const LAST_OUTPUT: Duration = Duration::from_millis(200);

/// What a program printed.
enum Output {
    Line(Vec<u8>),
    Errors(Vec<u8>),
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

/// Runs `child` on `requests`, until it has answered them, ends or `is_cancelled`.
/// It has ended after this.
pub(super) fn run(
    mut child: Child,
    requests: &str,
    is_cancelled: &AtomicBool,
) -> Result<Answers, String> {
    let answers = talk(&mut child, requests, is_cancelled);
    let _ = child.kill();
    let _ = child.wait();
    answers
}

fn talk(child: &mut Child, requests: &str, is_cancelled: &AtomicBool) -> Result<Answers, String> {
    let (Some(mut stdin), Some(stdout), Some(mut stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        unreachable!("all three are piped");
    };
    // A pipe holds little, so each has a thread. The program ends when its input is
    // closed, also when this process is killed.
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
    let (sender, outputs) = mpsc::channel();
    let errors_sender = sender.clone();
    std::thread::spawn(move || {
        let mut buffer = [0; 8 * 1024];
        while let Ok(length @ 1..) = stderr.read(&mut buffer) {
            if errors_sender
                .send(Output::Errors(buffer[..length].to_vec()))
                .is_err()
            {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        let mut stdout = BufReader::new(stdout);
        loop {
            let mut line = Vec::new();
            if !matches!(stdout.read_until(b'\n', &mut line), Ok(1..))
                || sender.send(Output::Line(line)).is_err()
            {
                break;
            }
        }
    });

    let mut answers = Vec::new();
    let mut is_done = false;
    let mut printed = Vec::new();
    let mut errors = Vec::new();
    let mut last = None;
    // A macro can take as long as it needs, as in Rust.
    loop {
        if is_cancelled.load(Ordering::Relaxed) {
            return Err("it was stopped".to_string());
        }
        // What the macro started can live on, and keeps the pipes open.
        if last.is_none() && child.try_wait().is_ok_and(|status| status.is_some()) {
            last = Some(Instant::now() + LAST_OUTPUT);
        }
        if last.is_some_and(|last| last < Instant::now()) {
            break;
        }
        let line = match outputs.recv_timeout(POLL) {
            Ok(Output::Line(line)) => line,
            Ok(Output::Errors(text)) => {
                errors.extend(text);
                continue;
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let text = std::str::from_utf8(&line)
            .ok()
            .and_then(|line| line.strip_suffix('\n'))
            .unwrap_or_default();
        if let Some(answer) = text.strip_prefix(ANSWER) {
            match Answers::read(answer)? {
                Answers::Each(answer) => answers.extend(answer),
                other => return Ok(other),
            }
        } else if let Some(answer) = text.strip_prefix(AGAIN) {
            let _ = to_child.send(format!("{answer}\n"));
        } else if let Some((id, question)) =
            (text.strip_prefix(PARSE)).and_then(|text| text.split_once(' '))
        {
            let answer = baml_macros::answer_question(question);
            let _ = to_child.send(format!("{id} {answer}\n"));
        } else if text == END {
            is_done = true;
            // It has nothing more to do.
            let _ = child.kill();
        } else {
            printed.extend(line);
            continue;
        }
        // The line break before it.
        printed.pop();
    }

    let errors = String::from_utf8_lossy(&errors);
    let (before, own) = errors.rsplit_once(NEXT).unwrap_or(("", &errors));
    let shown = if is_done { &errors } else { before };
    for text in [&String::from_utf8_lossy(&printed), shown] {
        let text = text.replace(NEXT, "");
        if !text.trim().is_empty() {
            #[allow(clippy::print_stderr)]
            {
                eprintln!("{}", text.trim_end());
            }
        }
    }
    if is_done {
        return Ok(Answers::Each(answers));
    }
    let status = child
        .wait()
        .map_err(|error| format!("cannot wait for it: {error}"))?;
    let own = own.trim();
    Ok(Answers::Stopped {
        answers,
        error: if own.is_empty() {
            format!("it stopped ({status})")
        } else {
            format!("it stopped ({status}): {own}")
        },
    })
}
