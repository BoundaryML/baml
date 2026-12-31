//! Small programs with a known answer: the lines marked `// error` are the
//! ones the compiler rejects, and no other.
//!
//! A file in `ownership/` starts with the declarations its programs share. Each
//! `//# name` begins a program: declarations, and the lines of a function.
//! The examples in `ownership.md` are checked the same way.

use std::{collections::BTreeSet, fmt::Write, path::Path};

use baml_compiler_diagnostics::Severity;
use baml_db::{ProjectDatabase, check::check_file, testing::setup_test_db};
use text_size::TextSize;

const MARK: &str = "// error";
const PROGRAM: &str = "//# ";

struct Program {
    name: String,
    /// Where its first line is in the file it came from.
    line: usize,
    code: String,
}

/// A program as a file of its own, and which line of the program each of its
/// lines is.
struct Built {
    source: String,
    lines: Vec<Option<usize>>,
}

/// `print(a, b)` in the programs prints both; BAML's functions take a fixed
/// number.
fn name_by_arguments(line: &str) -> String {
    const CALL: &str = "print(";
    let mut out = String::new();
    let mut rest = line;
    while let Some(start) = rest.find(CALL) {
        let (before, call) = rest.split_at(start + CALL.len());
        let (mut depth, mut arguments) = (0, 1);
        for letter in call.chars() {
            match letter {
                '(' | '[' | '{' => depth += 1,
                ')' if depth == 0 => break,
                ')' | ']' | '}' => depth -= 1,
                ',' if depth == 0 => arguments += 1,
                _ => {}
            }
        }
        out.push_str(&before[..before.len() - 1]);
        if arguments > 1 {
            out.push_str(&arguments.to_string());
        }
        out.push('(');
        rest = call;
    }
    out + rest
}

/// Puts the declarations of `code` beside the function that its other lines
/// make up.
fn build(shared: &str, parameters: &str, code: &str) -> Built {
    let mut declarations = Vec::new();
    let mut statements = Vec::new();
    // Inside a declaration: how many braces are open, once there was one.
    let mut open: Option<(i64, bool)> = None;
    for (index, line) in code.lines().enumerate() {
        let word = line.split([' ', '<']).next().unwrap_or_default();
        if open.is_none()
            && ["class", "function", "global", "interface", "enum", "type"].contains(&word)
        {
            open = Some((0, word == "global" || word == "type"));
        }
        let Some((depth, closes)) = &mut open else {
            statements.push((index, line));
            continue;
        };
        declarations.push((index, line));
        for letter in line.chars() {
            match letter {
                '{' => (*depth, *closes) = (*depth + 1, true),
                '}' => *depth -= 1,
                _ => {}
            }
        }
        if *depth == 0 && *closes {
            open = None;
        }
    }
    let mut built = Built {
        source: String::new(),
        lines: Vec::new(),
    };
    let mut add = |line: &str, from: Option<usize>| {
        built.source.push_str(&name_by_arguments(line));
        built.source.push('\n');
        built.lines.push(from);
    };
    add("// ownership: checked", None);
    shared.lines().for_each(|line| add(line, None));
    for (index, line) in declarations {
        add(line, Some(index));
    }
    add(&format!("function program({parameters}) -> void {{"), None);
    for (index, line) in statements {
        add(line, Some(index));
    }
    add("}", None);
    built
}

/// Checks each program, and says what is wrong with the answers.
fn wrong_answers(shared: &str, parameters: &str, programs: &[Program]) -> Vec<String> {
    let mut db = setup_test_db("");
    let path = {
        let file = db.workspace_files()[0];
        db.file_location(file).to_path_buf()
    };
    programs
        .iter()
        .filter_map(|program| wrong_answer(&mut db, &path, shared, parameters, program))
        .collect()
}

fn wrong_answer(
    db: &mut ProjectDatabase,
    path: &Path,
    shared: &str,
    parameters: &str,
    program: &Program,
) -> Option<String> {
    let built = build(shared, parameters, &program.code);
    let root = db.source_root_for_path(path).expect("the test's package");
    db.add_or_update_file_in(root, path, &built.source)
        .expect("the program is not a duplicate");
    let file = db.get_file(path).expect("the file was just added");
    let line_of = |offset: TextSize| built.source[..usize::from(offset)].matches('\n').count();
    let mut found = BTreeSet::new();
    let mut messages = String::new();
    for error in check_file(db, file) {
        if error.severity != Severity::Error {
            continue;
        }
        let at = error
            .primary_span()
            .map_or(0, |span| line_of(span.range.start()));
        found.insert(built.lines[at]);
        let _ = writeln!(
            messages,
            "    line {}: {} {}   {}",
            built.lines[at].map_or("of the start".to_owned(), |line| (line + 1).to_string()),
            error.code(),
            error.message,
            built.source.lines().nth(at).unwrap_or_default().trim(),
        );
    }
    let marked: BTreeSet<Option<usize>> = program
        .code
        .lines()
        .enumerate()
        .filter(|(_, line)| line.contains(MARK))
        .map(|(index, _)| Some(index))
        .collect();
    (found != marked).then(|| {
        let missing: Vec<String> = marked
            .difference(&found)
            .flatten()
            .map(|line| (line + 1).to_string())
            .collect();
        format!(
            "{} (line {}), not rejected: [{}]\n{messages}",
            program.name,
            program.line,
            missing.join(", ")
        )
    })
}

/// What the compiler doesn't have yet. A program that uses it waits.
const NOT_YET: [&str; 5] = [
    "global_spawn",
    "AnyFunction",
    "SharedFunction",
    "MutFunction",
    "OnceFunction",
];

fn check(shared: &str, parameters: &str, mut programs: Vec<Program>) {
    programs.retain(|program| NOT_YET.iter().all(|word| !program.code.contains(word)));
    // One database for each thread: only the program's file changes in it.
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let size = programs.len().div_ceil(threads).max(1);
    let wrong: Vec<String> = std::thread::scope(|scope| {
        let parts: Vec<_> = programs
            .chunks(size)
            .map(|part| scope.spawn(move || wrong_answers(shared, parameters, part)))
            .collect();
        parts
            .into_iter()
            .flat_map(|part| part.join().expect("the check panicked"))
            .collect()
    });
    assert!(
        wrong.is_empty(),
        "{} of {} programs:\n{}",
        wrong.len(),
        programs.len(),
        wrong.join("\n")
    );
}

/// The parameters in a `//# start(…)` line, the declarations, and the
/// programs.
fn read(text: &str) -> (String, String, Vec<Program>) {
    let mut lines = text.lines().enumerate();
    let (_, start) = lines.next().expect("a first line");
    let parameters = start
        .strip_prefix("//# start(")
        .and_then(|rest| rest.strip_suffix(')'))
        .expect("the first line says what the programs start with");
    let mut shared = String::new();
    let mut programs: Vec<Program> = Vec::new();
    for (index, line) in lines {
        if let Some(name) = line.strip_prefix(PROGRAM) {
            programs.push(Program {
                name: name.to_owned(),
                line: index + 2,
                code: String::new(),
            });
            continue;
        }
        let code = match programs.last_mut() {
            Some(program) => &mut program.code,
            None => &mut shared,
        };
        code.push_str(line);
        code.push('\n');
    }
    (parameters.to_owned(), shared, programs)
}

macro_rules! cases {
    ($($name:ident),*) => {$(
        #[test]
        fn $name() {
            let (parameters, shared, programs) =
                read(include_str!(concat!("ownership/", stringify!($name), ".baml")));
            check(&shared, &parameters, programs);
        }
    )*};
}

cases!(flow, new, defer);

/// What the spec writes shorter than real code, as its section 2.4 says.
const SHORTHAND: [(&str, &str); 7] = [
    ("implements Clone", "implements baml.Clone"),
    ("extends Clone", "extends baml.Clone"),
    ("c: Clone", "c: baml.Clone"),
    ("keep: (int) -> bool)", "keep: (int) -> bool throws never)"),
    ("f: once () -> void,", "f: once () -> void throws never,"),
    (
        "keep: (int) -> bool\n",
        "keep: (int) -> bool throws never\n",
    ),
    (
        "-> (mut (string) -> void) lends",
        "-> (mut (string) -> void throws never) lends",
    ),
];

/// The examples of the spec, which start with what its section 2.6 declares.
#[test]
fn spec() {
    let (parameters, shared, _) = read(include_str!("ownership/spec.baml"));
    let mut text = include_str!("../../../docs/ownership/ownership.md").to_owned();
    for (short, written) in SHORTHAND {
        assert!(text.contains(short), "the spec doesn't say `{short}`");
        text = text.replace(short, written);
    }
    let mut programs: Vec<Program> = Vec::new();
    let mut section = "";
    let mut inside = false;
    for (index, line) in text.lines().enumerate() {
        match line {
            "```baml" => {
                inside = true;
                programs.push(Program {
                    name: section.to_owned(),
                    line: index + 2,
                    code: String::new(),
                });
            }
            "```" => inside = false,
            _ if inside => {
                let program = programs.last_mut().expect("the example this line is in");
                program.code.push_str(line);
                program.code.push('\n');
            }
            _ if line.starts_with('#') => section = line.trim_start_matches(['#', ' ']),
            _ => {}
        }
    }
    check(&shared, &parameters, programs);
}

/// Whether a value has to end depends on every class its own leads to. There
/// are more ways through these classes than anything could walk.
#[test]
fn classes_that_all_refer_to_each_other() {
    const CLASSES: usize = 24;
    let mut classes = String::new();
    for class in 0..CLASSES {
        writeln!(classes, "class C{class} {{").unwrap();
        for other in 0..CLASSES {
            writeln!(classes, "  c{other}: C{other}?").unwrap();
        }
        classes.push_str("}\n");
    }
    let program = Program {
        name: "gives one away".to_owned(),
        line: 1,
        code: "own kept = first;\nfirst;  // error".to_owned(),
    };
    check(&classes, "own first: C0", vec![program]);
}
