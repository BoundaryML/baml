class Agrees {}

class UnexpectedDiagnostics {
    codes: string[],
    messages: string[],
}

class UnexpectedCompile {}

class OtherCodes {
    expected: string[],
    codes: string[],
    messages: string[],
}

class Mislocated {
    at: Region,
    diagnostics: Located[],
}

class Located {
    code: string,
    at: Region?,
}

class InitThrew {
    message: string,
}

class MissingTests {
    names: string[],
    defined: string[],
}

class FailedTests {
    failures: Failure[],
}

class Failure {
    name: string,
    reason: string,
}

type Outcome = Agrees
    | UnexpectedDiagnostics
    | UnexpectedCompile
    | OtherCodes
    | Mislocated
    | InitThrew
    | MissingTests
    | FailedTests;

function agrees(outcome: Outcome) -> bool throws never {
    outcome is Agrees
}

class CompileFailed {
    diagnostics: reflect.Diagnostic[],
}

type Compiled = reflect.Package | CompileFailed | InitThrew;

function compile(files: map<string, string>) -> Compiled throws never {
    reflect.Package.compile(files) catch (e) {
        reflect.errors.CompilationError => CompileFailed {
            diagnostics: e.diagnostics,
        },
        _ => InitThrew { message: `${e}` },
    }
}

function verify(case: Case) -> Outcome throws never {
    if (case.files.length() == 0) {
        throw baml.panics.Unreachable {
            message: "a case must have at least one file",
        };
    }
    match (compile(case.files)) {
        let failed: CompileFailed => match (case.key) {
            Compiles => {
                UnexpectedDiagnostics {
                    codes: codes_of(failed.diagnostics),
                    messages: messages_of(failed.diagnostics),
                }
            },
            let rejected: Rejected => check_rejection(rejected, failed.diagnostics),
        },
        let threw: InitThrew => threw,
        let package: reflect.Package => match (case.key) {
            let expected: Compiles => run_tests(package, expected.tests),
            Rejected => UnexpectedCompile {},
        },
    }
}

function codes_of(diagnostics: reflect.Diagnostic[]) -> string[] throws never {
    diagnostics.map((d) -> { d.code })
}

function messages_of(diagnostics: reflect.Diagnostic[]) -> string[] throws never {
    diagnostics.map((d) -> { d.message })
}

function sorted(values: string[]) -> string[] throws never {
    values.slice(0, values.length()).sort_by_key((v) -> { v })
}

function check_rejection(expected: Rejected, diagnostics: reflect.Diagnostic[]) -> Outcome
    throws never
{
    let codes = codes_of(diagnostics);
    if (sorted(codes) != sorted(expected.codes())) {
        return OtherCodes {
            expected: expected.codes(),
            codes,
            messages: messages_of(diagnostics),
        };
    }
    let inside = diagnostics.some((d) -> { within(d, expected.at) });
    if (inside) {
        Agrees {}
    } else {
        Mislocated {
            at: expected.at,
            diagnostics: diagnostics.map((d) -> { locate(d) }),
        }
    }
}

function within(d: reflect.Diagnostic, at: Region) -> bool throws never {
    let span = d.span ?? return false;
    let file = span.file ?? return false;
    file == at.file && span.start >= at.start && span.end <= at.end
}

function locate(d: reflect.Diagnostic) -> Located throws never {
    let at: Region? = match (d.span) {
        let span: reflect.Span => match (span.file) {
            let file: string => Region {
                file,
                start: span.start,
                end: span.end,
            },
            null => null,
        },
        null => null,
    };
    Located { code: d.code, at }
}

type TestTable = map<string, () -> null throws unknown>;

function run_tests(package: reflect.Package, names: string[]) -> Outcome throws never {
    let tests: TestTable | InitThrew = package.tests() catch_all (e) {
        _ => InitThrew { message: `${e}` },
    };
    match (tests) {
        let threw: InitThrew => threw,
        let table: TestTable => {
            let missing = names.filter((n) -> { !table.has(n) });
            if (missing.length() > 0) {
                return MissingTests {
                    names: missing,
                    defined: table.keys().collect(),
                };
            }
            let failures = table.keys().collect().filter_map((n) -> {
                failure_of(table, n)
            });
            if (failures.length() > 0) {
                FailedTests { failures }
            } else {
                Agrees {}
            }
        },
    }
}

function failure_of(table: TestTable, name: string) -> Failure? throws never {
    let run = table.get(name) ?? return null;
    let passed: Failure? = null;
    {
        run();
        passed
    } catch (e) {
        baml.panics.Panic => Failure {
            name,
            reason: `${e}`,
        },
        _ => Failure {
            name,
            reason: `${e}`,
        },
    }
}

class ItemReport {
    id: string,
    produced: int,
    disagreements: Checked[],
}

class Checked {
    index: int,
    outcome: Outcome,
}

function verify_at(item: Item, seed: Seed) -> Outcome? throws never {
    let candidate = generate(item, seed) ?? return null;
    let outcome = verify(candidate.case);
    if (!agrees(outcome)) {
        return outcome;
    }
    match (foil_of(item, seed)) {
        let foil: Foil => verify(foil.case),
        null => Agrees {},
    }
}

function verify_item(item: Item, count: int) -> ItemReport throws never {
    let id = item.id();
    let checked: Checked[] = baml.iter.Range.new(0, count)
        .filter_map((i) -> {
            let outcome = verify_at(item, seed_for(id, i)) ?? return null;
            Checked { index: i, outcome }
        })
        .collect();
    ItemReport {
        id,
        produced: checked.length(),
        disagreements: checked.filter((c) -> { !agrees(c.outcome) }),
    }
}

function conforms(status: Status, report: ItemReport) -> bool throws never {
    if (report.produced == 0) {
        return false;
    }
    let all_disagree = report.disagreements.length() == report.produced;
    match (status) {
        Verified => report.disagreements.length() == 0,
        let d: CompilerDiverges => {
            all_disagree
                && report.disagreements.every((c) -> { contradicts(d.contradiction, c.outcome) })
        },
        SpecOnly => all_disagree,
    }
}

function contradicts(contradiction: Contradiction, outcome: Outcome) -> bool throws never {
    match (contradiction) {
        Contradiction.Accepts => outcome is UnexpectedCompile,
        Contradiction.Rejects => outcome is UnexpectedDiagnostics,
        Contradiction.Misreports => outcome is OtherCodes || outcome is Mislocated,
    }
}
