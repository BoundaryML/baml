//! Runs the program of a macro, and answers what it asks.

use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

use baml_macros::Answers;

// The program sends lines, and gets a line for each. No other output gets between
// them: see `macro_pipe` in `bex2_runtime`.

/// It asks for the requests.
const READY: &str = "ready";

/// Then comes the answer to the next request.
const ANSWER: &str = "answer ";

/// Then comes a question about code.
const PARSE: &str = "parse ";

/// All requests have an answer.
const END: &str = "end";

/// How the runtime starts what it says about an error that ended the program.
const FATAL: &str = "error (uncaught exception)";

/// How often a program that says nothing is looked after.
const POLL: Duration = Duration::from_millis(50);

/// How long the last output of a program that has ended can take to arrive.
const LAST_OUTPUT: Duration = Duration::from_millis(200);

/// What a program sent.
enum Output {
    Message(String),
    /// A line of what it printed, with its line break if it has one.
    Printed(Vec<u8>),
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
    let (Some(mut stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        unreachable!("all three are piped");
    };
    // A pipe holds little, so each has a thread. The program ends when its input is
    // closed, also when this process is killed.
    let (to_child, replies) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for reply in replies {
            // A child that ends early closes the pipe, and its exit says why.
            if stdin.write_all(format!("{reply}\n").as_bytes()).is_err() {
                break;
            }
        }
    });
    let (sender, outputs) = mpsc::channel();
    let printed = sender.clone();
    std::thread::spawn(move || {
        let mut stderr = BufReader::new(stderr);
        let mut line = Vec::new();
        while matches!(stderr.read_until(b'\n', &mut line), Ok(1..)) {
            if (printed.send(Output::Printed(std::mem::take(&mut line)))).is_err() {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        for message in BufReader::new(stdout).lines().map_while(Result::ok) {
            if sender.send(Output::Message(message)).is_err() {
                break;
            }
        }
    });

    let mut answers = Vec::new();
    let mut is_done = false;
    let mut fatal = Vec::new();
    let mut last = None;
    // A macro can take as long as it needs, as in Rust.
    loop {
        if is_cancelled.load(Ordering::Relaxed) {
            return Err("it was stopped".to_string());
        }
        // What the macro started can live on, and keeps the errors open.
        if last.is_none() && child.try_wait().is_ok_and(|status| status.is_some()) {
            last = Some(Instant::now() + LAST_OUTPUT);
        }
        if last.is_some_and(|last| last < Instant::now()) {
            break;
        }
        let message = match outputs.recv_timeout(POLL) {
            Ok(Output::Message(message)) => message,
            Ok(Output::Printed(line)) => {
                if fatal.is_empty() && !line.starts_with(FATAL.as_bytes()) {
                    // At once, to see what a macro that takes long does.
                    let _ = std::io::stderr().write_all(&line);
                } else {
                    fatal.extend(line);
                }
                continue;
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let reply = if message == READY {
            requests.to_string()
        } else if let Some(answer) = message.strip_prefix(ANSWER) {
            match Answers::read(answer)? {
                Answers::Each(answer) => answers.extend(answer),
                other => return Ok(other),
            }
            String::new()
        } else if let Some(question) = message.strip_prefix(PARSE) {
            baml_macros::answer_question(question)
        } else if message == END {
            is_done = true;
            // It has nothing more to do, but its last output can still be on the way.
            let _ = child.kill();
            continue;
        } else {
            return Err("it said something that this command does not know".to_string());
        };
        let _ = to_child.send(reply);
    }

    if is_done {
        let _ = std::io::stderr().write_all(&fatal);
        return Ok(Answers::Each(answers));
    }
    let status = child
        .wait()
        .map_err(|error| format!("cannot wait for it: {error}"))?;
    let fatal = String::from_utf8_lossy(&fatal);
    Ok(Answers::Stopped {
        answers,
        error: match fatal.trim() {
            "" => format!("it stopped ({status})"),
            fatal => format!("it stopped ({status}): {fatal}"),
        },
    })
}
