class MatrixResult {
    markdown: string,
    output_file: string,
    json_file: string,
    report: SymbolMatrix,
    carried: int,
    queued: int,
}

class CheckResult {
    output_file: string,
    json_file: string,
    comparison: BaselineComparison,
    report: SymbolMatrix,
}

function build_matrix(
    baml_surface_file: string = "tools/stdlib-matrix/data/baml_surface.json",
    ts_surface_file: string = "tools/stdlib-matrix/data/ts_surface.json",
    output_file: string = "tools/stdlib-matrix/report/matrix.md",
    json_file: string = "tools/stdlib-matrix/report/matrix.json",
    baml_surface_sha256: string = "",
    previous_file: string = "",
    review_all: bool = false,
    previous: Revision? = null,
) -> MatrixResult {
    if (baml_surface_sha256.length() == 0) {
        throw baml.errors.InvalidArgument {
            message: "baml_surface_sha256 is required — it is the ratchet key; the run wrapper computes it",
        };
    }
    let matrix = build_symbol_matrix(load_baml_surface(baml_surface_file), load_ts_surface(ts_surface_file), baml_surface_sha256);
    let carried = 0;
    let queued = matrix.baml.length();
    let revision: Revision? = if (previous == null && previous_file.length() > 0) {
        load_revision(previous_file)
    } else {
        previous
    };
    if (!review_all) {
        if let before: Revision = revision {
            let outcome = apply_revision(matrix, before);
            matrix = outcome.matrix;
            carried = outcome.carried;
            queued = outcome.queued;
        }
    }
    MatrixResult {
        markdown: render_matrix_markdown(matrix),
        output_file: output_file,
        json_file: json_file,
        report: matrix,
        carried: carried,
        queued: queued,
    }
}

function check_matrix(
    baml_surface_file: string = "tools/stdlib-matrix/data/baml_surface.json",
    ts_surface_file: string = "tools/stdlib-matrix/data/ts_surface.json",
    output_file: string = "tools/stdlib-matrix/report/matrix.md",
    json_file: string = "tools/stdlib-matrix/report/matrix.json",
    baml_surface_sha256: string = "",
    baseline_file: string = "",
    previous_file: string = "",
    review_all: bool = false,
) -> CheckResult {
    if (baseline_file.length() == 0) {
        throw baml.errors.InvalidArgument {
            message: "baseline_file is required — pass a previously generated report to compare against",
        };
    }
    let result = build_matrix(
        baml_surface_file = baml_surface_file,
        ts_surface_file = ts_surface_file,
        output_file = output_file,
        json_file = json_file,
        baml_surface_sha256 = baml_surface_sha256,
        previous_file = previous_file,
        review_all = review_all,
    );
    let baseline: ReportHeader? = if (baml.fs.exists(baseline_file)) {
        load_report(baseline_file)
    } else {
        null
    };
    CheckResult {
        output_file: output_file,
        json_file: json_file,
        comparison: compare_to_baseline(baseline, result.report),
        report: result.report,
    }
}

class AlignedMatrixResult {
    markdown: string,
    output_file: string,
    json_file: string,
    report: SymbolMatrix,
    carried: int,
    sessions: int,
    judged: int,
    rejected: string[],
    failures: int,
}

function build_matrix_aligned(
    baml_surface_file: string = "tools/stdlib-matrix/data/baml_surface.json",
    ts_surface_file: string = "tools/stdlib-matrix/data/ts_surface.json",
    output_file: string = "tools/stdlib-matrix/report/matrix.md",
    json_file: string = "tools/stdlib-matrix/report/matrix.json",
    baml_surface_sha256: string = "",
    previous_file: string = "",
    review_all: bool = false,
    concurrency: int = 0,
    repo_root: string = ".",
    type_system_file: string = "baml_language/TYPE_SYSTEM.md",
    skill_cache: string = "tools/stdlib-matrix/data/baml_skill.md",
    baml_bin: string = "baml",
    scratch_root: string = "tools/stdlib-matrix/data/scratch",
    only: string = "",
) -> AlignedMatrixResult {
    let revision: Revision? = if (previous_file.length() > 0) {
        load_revision(previous_file)
    } else {
        null
    };
    let base = build_matrix(
        baml_surface_file = baml_surface_file,
        ts_surface_file = ts_surface_file,
        output_file = output_file,
        json_file = json_file,
        baml_surface_sha256 = baml_surface_sha256,
        review_all = review_all,
        previous = revision,
    );
    let skill = load_skill(skill_cache);
    report_progress(`skill loaded, ${skill.length()} bytes`);
    let box = build_toolbox(repo_root, type_system_file, baml_bin, skill, scratch_root);
    let outcome = align_matrix(base.report, box, revision, concurrency, only);
    AlignedMatrixResult {
        markdown: render_matrix_markdown(outcome.matrix),
        output_file: output_file,
        json_file: json_file,
        report: outcome.matrix,
        carried: base.carried,
        sessions: outcome.sessions,
        judged: outcome.judged,
        rejected: outcome.rejected,
        failures: outcome.matrix.failures.length(),
    }
}

class ToolReport {
    doc_sections: string[],
    skill_bytes: int,
    answers: string[],
}

function dump_tools(
    repo_root: string = ".",
    type_system_file: string = "baml_language/TYPE_SYSTEM.md",
    skill_cache: string = "tools/stdlib-matrix/data/baml_skill.md",
    baml_bin: string = "baml",
    scratch_root: string = "tools/stdlib-matrix/data/scratch",
    tool: string = "",
    argument: string = "",
) -> ToolReport {
    let skill = load_skill(skill_cache);
    let box = build_toolbox(repo_root, type_system_file, baml_bin, skill, scratch_root);
    let answers: string[] = [];
    if (tool.length() > 0) {
        answers.push(run_tool(box, tool, argument));
    } else {
        answers.push(run_tool(box, "search", "run a subprocess"));
        answers.push(run_tool(box, "describe", "baml.sys.run"));
        answers.push(run_tool(box, "describe", "baml.time"));
        answers.push(run_tool(box, "describe", "spaw"));
        answers.push(run_tool(box, "examples", "baml.sys.run"));
        answers.push(run_tool(box, "docs", "Pattern Matching"));
        answers.push(run_tool(box, "invented", "anything"));
    }
    ToolReport { doc_sections: box.doc_headings, skill_bytes: box.skill.length(), answers: answers }
}

class PlanReport {
    sessions: int,
    symbols_queued: int,
    largest: string,
    sample: string,
}

function dump_plan(
    baml_surface_file: string = "tools/stdlib-matrix/data/baml_surface.json",
    ts_surface_file: string = "tools/stdlib-matrix/data/ts_surface.json",
    subject: string = "(globals).Date",
) -> PlanReport {
    let matrix = build_symbol_matrix(load_baml_surface(baml_surface_file), load_ts_surface(ts_surface_file), "inspection");
    let requests = session_requests(matrix, null);
    let queued = 0;
    let largest = "";
    let most = 0;
    let sample = "";
    for (let request in requests) {
        queued += request.ts_lines.length();
        if (request.ts_lines.length() > most) {
            most = request.ts_lines.length();
            largest = `${request.subject} (${request.ts_lines.length()} symbols)`;
        }
        if (request.subject.to_lower_case().includes(subject.trim().to_lower_case())) {
            sample
                = render_turns(
                    [
                        Turn { role: "system", text: session_rules() },
                        Turn { role: "user", text: session_user(request) },
                    ],
                );
        }
    }
    PlanReport {
        sessions: requests.length(),
        symbols_queued: queued,
        largest: largest,
        sample: sample,
    }
}
