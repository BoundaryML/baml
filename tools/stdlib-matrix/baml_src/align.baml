const AlignerBase = openai.ResponsesClient.new(model = "gpt-5.5");

const Aligner = ai.clients.Retry.new(
    AlignerBase,
    max_attempts = 4,
    backoff = ai.clients.Backoff.new(initial_ms = 1000, multiplier = 2),
);

class Turn {
    role: string,
    text: string,
}

function render_turns(turns: Turn[]) -> string {
    let parts: string[] = [];
    for (let turn in turns) {
        parts.push(`[${turn.role}]\n${turn.text}`);
    }
    parts.join("\n\n")
}

function first_line(doc: string?) -> string {
    let text = doc ?? "";
    if (text.length() == 0) {
        ""
    } else {
        `  // ${text.lines().at(0) ?? ""}`
    }
}

function ts_line(symbol: TsSymbol) -> string {
    `- [${symbol.id}] ${symbol.signature.lines().at(0) ?? ""}${first_line(symbol.doc)}`
}

function prior_line(judgement: Judgement) -> string {
    let counterpart = if (judgement.baml.length() > 0) {
        judgement.baml.join(", ")
    } else {
        "nothing"
    };
    `- [${judgement.ts}] was ${judgement.verdict} with ${counterpart} — ${judgement.reason ?? "no reason recorded"}`
}

function ts_by_id(matrix: SymbolMatrix) -> map<string, TsSymbol> {
    let index: map<string, TsSymbol> = {};
    for (let symbol in matrix.ts) {
        let _ = index.set(symbol.id, symbol);
    }
    index
}

function sort_judgements(matrix: SymbolMatrix) -> null {
    matrix.judgements.sort_by_key((judgement) -> {
        `${judgement.ts}${field_separator()}${judgement.baml.join(",")}`
    });
    null
}

function call_limit() -> int {
    8
}

function effective_limit(requested: int) -> int {
    if (requested > 0) {
        requested
    } else {
        call_limit()
    }
}

function report_progress(message: string) -> void {
    baml.io.eprintln(`  stdlib-matrix: ${message}`);
}

class Lookup {
    tool: string @description("one of: describe, search, examples, docs"),
    query: string,
    why: string? @description("what you expect to learn, under 10 words"),
}

class Investigate {
    lookups: Lookup[] @description("at most 4 at a time"),
}

class Finding {
    ts: string @description("the TypeScript id from inside [ ], exactly as written"),
    verdict: "match" | "divergent" | "unnecessary" | "none",
    baml: string[] @description(
        "full dotted BAML paths, e.g. baml.time.Instant.now; empty for none and usually for unnecessary",
    ),
    confidence: "high" | "medium" | "low",
    reason: string @description("under 20 words"),
    divergence: string? @description("how the two differ; only for divergent, under 25 words"),
    example: CodeExample? @description("only where seeing both spellings teaches something prose cannot"),
}

class Answer {
    findings: Finding[],
}

type Step = Investigate | Answer;

class SessionRequest {
    subject: string,
    ts_ids: string[],
    ts_lines: string[],
    prior_lines: string[],
}

type SessionResult = Answer | PassFailure;

function session_rules() -> string {
    `
        You are mapping the TypeScript standard library onto BAML's, for a developer who
        knows TypeScript and wants to know how to do the same thing in BAML.

        You will be shown TypeScript symbols. For each one, decide what a BAML developer
        would do instead, and say so. You do not know the BAML standard library from
        memory — look it up. Guessing at a symbol that does not exist is the one failure
        that matters here, because it is indistinguishable from an answer.

        Tools, one JSON object each:
          describe  a BAML symbol or namespace by name — \`baml.sys.run\`, \`baml.time\`
          search    what something does, in words — "run a subprocess", "parse a date"
          examples  real call sites for a symbol, from the BAML repository
          docs      one section of the BAML type system reference

        \`search\` is the one to reach for first when you do not know the name, which is
        most of the time. \`describe\` is for confirming a name you have.

        Answer once per TypeScript symbol, with one of:
          match        the same operation, reached the same way
          divergent    the same operation, reached differently — say how in \`divergence\`
          unnecessary  BAML makes the question not arise
          none         nothing in BAML does this symbol's job

        \`unnecessary\` is the verdict that needs care, and it is often the right one.
        \`Array.isArray\` is not missing from BAML and has no counterpart: BAML checks
        types by pattern matching, so the question only comes up for a value in a union,
        and \`foo is int[]\` answers it there. Say that, rather than "none". The same goes
        for anything the language answers instead of the library — \`typeof\` against
        \`match\`, \`instanceof\` against a type pattern.

        Do not assume BAML's semantics; look them up. BAML values are mutable and arrays
        are references, so anything you would justify with "values are immutable" is
        probably wrong.

        Name TypeScript symbols by the id inside [ ], exactly as written. Name BAML
        symbols by their full dotted path, the way \`describe --search\` prints it —
        \`baml.time.Instant.now\`, not \`Instant.now\`. A BAML path you have not seen in a
        tool result does not exist.

        \`match\` and \`divergent\` must name at least one BAML symbol — they are claims
        that something over there does this job, so they have to say what. If the answer
        is syntax rather than a symbol — indexing, an operator, \`.to_string()\` — that is
        \`unnecessary\`, with an example. If you could not find anything, that is \`none\`,
        with a reason saying what you looked for.

        Prefer "none" over a strained pairing. TypeScript has plenty BAML has not, and
        saying so is a finding rather than a failure to try harder.

        Attach an \`example\` only where seeing both spellings teaches something the
        reason cannot — a divergence, or an \`unnecessary\` whose answer is syntax rather
        than a symbol. Most findings want none.

        An example's \`baml\` field is compiled before your answer is accepted. It must be
        a complete BAML file: declarations at the top level, statements inside a
        function. This compiles:

          function example() -> string {
              let parts = "a,b,c".split(",");
              parts.join("-")
          }

        If it does not compile you will be shown the error and asked again. Dropping the
        example is a fine outcome; an example that does not compile is not, because it is
        the part a reader will copy.
    `
}

function session_system(box: Toolbox) -> string {
    `
        ${box.skill}

        ---

        ${session_rules()}
    `
}

function session_user(request: SessionRequest) -> string {
    let prior = if (request.prior_lines.length() > 0) {
        `

A previous run concluded the following. The symbols have changed since, so these
are up for review — repeat a conclusion if it still holds.
${request.prior_lines.join("\n")}`
    } else {
        ""
    };
    `TypeScript symbols in ${request.subject}:
${request.ts_lines.join("\n")}${prior}

Look up what you need, then answer for every symbol above.`
}

function session_step(transcript: string) -> Step {
    client: Aligner
    prompt: `
        ${transcript}

        ${ctx.output_format()}
    `
}

function session_final(transcript: string) -> Answer {
    client: Aligner
    prompt: `
        ${transcript}

        ${ctx.output_format()}
    `
}

function preflight(question: string) -> string {
    client: Aligner
    prompt: `${question}`
}

function check_client() -> null {
    let _ = preflight("Reply with one word: ready") catch_all (error) {
        _ => {
            throw baml.errors.InvalidArgument {
                message: `the model client rejected a trial call, so every session would fail the same way.\n${error}\nCheck OPENAI_API_KEY, and that this account may use the model the Aligner client names.`,
            };
        },
    };
    null
}

function lookup_rounds() -> int {
    6
}

function lookups_per_round() -> int {
    4
}

function run_session(
    box: Toolbox,
    request: SessionRequest,
    baml_names: map<string, string>,
) -> SessionResult {
    let turns: Turn[] = [
        Turn { role: "system", text: session_system(box) },
        Turn { role: "user", text: session_user(request) },
    ];
    let asked: map<string, bool> = {};
    for (let id in request.ts_ids) {
        let _ = asked.set(id, true);
    }

    let collected: Finding[] = [];
    let covered: map<string, bool> = {};
    let held: map<string, Finding> = {};

    let round = 0;
    let attempts = 0;
    let steps = 0;
    let step_limit = lookup_rounds() + answer_attempts() + 1;
    let answered = false;
    let failure = `no answer after ${lookup_rounds()} rounds of lookups`;

    while (!answered && steps < step_limit) {
        steps += 1;
        let final_round = round >= lookup_rounds();
        if (final_round && attempts == 0) {
            turns.push(
                Turn {
                    role: "user",
                    text: "No more lookups are available. Answer now for every symbol, using only what you have seen. A symbol you could not resolve is `none` with a reason.",
                },
            );
        }
        let attempt: Step? = if (final_round) {
            session_final(render_turns(turns))
        } else {
            session_step(render_turns(turns))
        } catch_all (error) {
            _ => {
                failure = `${error}`;
                null
            },
        };
        let step = match (attempt) {
            null => {
                break;
            },
            let taken: Step => taken,
        };
        match (step) {
            let investigate: Investigate => {
                round += 1;
                turns.push(Turn { role: "assistant", text: render_lookups(investigate) });
                turns.push(Turn { role: "tool", text: run_lookups(box, investigate) });
            },
            let answer: Answer => {
                attempts += 1;
                let complaints: string[] = [];
                for (let finding in answer.findings) {
                    if (!asked.has(finding.ts)) {
                        report_progress(`${request.subject}: answered about ${finding.ts}, which it was not shown`);
                        continue;
                    }
                    if (covered.has(finding.ts)) {
                        continue;
                    }
                    match (finding_fault(box, finding, baml_names)) {
                        null => {
                            let _ = covered.set(finding.ts, true);
                            collected.push(finding);
                        },
                        let fault: string => {
                            let _ = held.set(finding.ts, finding);
                            complaints.push(fault);
                        },
                    }
                }

                let missing: string[] = [];
                for (let id in request.ts_ids) {
                    if (!covered.has(id)) {
                        missing.push(id);
                    }
                }
                if (missing.length() == 0 || attempts >= answer_attempts()) {
                    answered = true;
                } else {
                    turns.push(Turn { role: "assistant", text: render_findings(answer) });
                    turns.push(
                        Turn { role: "user", text: retry_turn(request, covered, complaints) },
                    );
                }
            },
        }
    }

    for (let id in request.ts_ids) {
        if (!covered.has(id)) {
            if let finding: Finding = held.get(id) {
                if let salvaged: Finding = without_faults(finding, baml_names) {
                    collected.push(salvaged);
                    let _ = covered.set(id, true);
                }
            }
        }
    }

    if (collected.length() == 0) {
        PassFailure { pass: "session", subject: request.subject, reason: failure }
    } else {
        Answer { findings: collected }
    }
}

function finding_fault(box: Toolbox, finding: Finding, baml_names: map<string, string>) -> string? {
    let unknown: string[] = [];
    for (let named in finding.baml) {
        if (resolve_baml_name(baml_names, named) == null) {
            unknown.push(named);
        }
    }
    if (unknown.length() > 0) {
        return `[${finding.ts}] these are not BAML symbols: ${unknown.join(", ")}. Look them up, or leave the baml list empty and say what you looked for.`;
    }
    if (finding.baml.length() == 0 && judgement_pairs_verdict(finding.verdict)) {
        return `[${finding.ts}] you said ${finding.verdict} but named no BAML symbol. Name what a developer would use, or say none if there is nothing.`;
    }
    if (finding.verdict == "divergent" && (finding.divergence ?? "").trim().length() == 0) {
        return `[${finding.ts}] you said divergent but did not say how they differ. Fill in divergence, or use match if they do not.`;
    }
    if (finding.verdict != "divergent" && (finding.divergence ?? "").trim().length() > 0) {
        return `[${finding.ts}] you gave a divergence but the verdict is ${finding.verdict}. Use divergent if they differ, or drop the divergence.`;
    }
    if let error: string = example_error(box, finding) {
        let snippet = clip(finding.example?.baml ?? "", complaint_budget());
        return `[${finding.ts}] this example does not compile:\n${snippet}\n\n${clip(error, complaint_budget())}`;
    }
    null
}

function complaint_budget() -> int {
    1500
}

function without_faults(finding: Finding, baml_names: map<string, string>) -> Finding? {
    let resolved: string[] = [];
    for (let named in finding.baml) {
        if let id: string = resolve_baml_name(baml_names, named) {
            resolved.push(id);
        }
    }
    if (resolved.length() == 0 && finding.baml.length() > 0 && finding.verdict != "none") {
        return null;
    }
    Finding {
        ts: finding.ts,
        verdict: finding.verdict,
        baml: resolved,
        confidence: finding.confidence,
        reason: finding.reason,
        divergence: finding.divergence,
        example: null,
    }
}

function answer_attempts() -> int {
    3
}

function retry_turn(
    request: SessionRequest,
    covered: map<string, bool>,
    complaints: string[],
) -> string {
    let missing: string[] = [];
    for (let id in request.ts_ids) {
        if (!covered.has(id)) {
            missing.push(`- ${id}`);
        }
    }
    let parts: string[] = [];
    if (complaints.length() > 0) {
        parts.push(complaints.join("\n\n"));
    }
    parts.push(
        `You have not answered for these symbols:\n${missing.join("\n")}\n\nAnswer for exactly these. Everything else you said is kept — do not repeat it. If something above would not compile or names a symbol that does not exist, fix it or leave it out; the finding matters, the example is optional.`,
    );
    parts.join("\n\n")
}

function example_error(box: Toolbox, finding: Finding) -> string? {
    let out: string? = null;
    if let example: CodeExample = finding.example {
        out = check_snippet(box, example.baml);
    }
    out
}

function render_findings(answer: Answer) -> string {
    let lines: string[] = [];
    for (let finding in answer.findings) {
        lines.push(`${finding.ts} ${finding.verdict} ${finding.baml.join(", ")}`);
    }
    lines.join("\n")
}

function render_lookups(investigate: Investigate) -> string {
    let lines: string[] = [];
    for (let lookup in investigate.lookups) {
        lines.push(`${lookup.tool} ${lookup.query}`);
    }
    lines.join("\n")
}

function lookup_budget() -> int {
    8000
}

function clip(text: string, budget: int) -> string {
    if (text.length() <= budget) {
        text
    } else {
        `${text.slice(0, budget)}\n… truncated at ${budget} characters; ask something narrower to see the rest`
    }
}

function run_lookups(box: Toolbox, investigate: Investigate) -> string {
    let blocks: string[] = [];
    let ran = 0;
    for (let lookup in investigate.lookups) {
        if (ran < lookups_per_round()) {
            ran += 1;
            let asked = clip(lookup.query, complaint_budget());
            let answer = clip(run_tool(box, lookup.tool, lookup.query), lookup_budget());
            blocks.push(`$ ${lookup.tool} ${asked}\n${answer}`);
        }
    }
    if (investigate.lookups.length() > ran) {
        blocks.push(
            `(${investigate.lookups.length() - ran} further lookups were not run — at most ${lookups_per_round()} per round)`,
        );
    }
    blocks.join("\n\n")
}

class AlignOutcome {
    matrix: SymbolMatrix,
    sessions: int,
    judged: int,
    rejected: string[],
}

function session_subject(symbol: TsSymbol) -> string {
    if (symbol.origin == "free") {
        symbol.symbol.at(0) ?? "(unknown)"
    } else {
        let module = symbol.symbol.at(0) ?? "";
        let container = symbol.symbol.at(1) ?? "";
        `${module}.${container}`
    }
}

function session_chunk() -> int {
    30
}

function session_requests(matrix: SymbolMatrix, revision: Revision?) -> SessionRequest[] {
    let judged: map<string, bool> = {};
    for (let judgement in matrix.judgements) {
        let _ = judged.set(judgement.ts, true);
    }

    let groups: map<string, TsSymbol[]> = {};
    let order: string[] = [];
    for (let symbol in matrix.ts) {
        if (judged.has(symbol.id)) {
            continue;
        }
        let subject = session_subject(symbol);
        if (!groups.has(subject)) {
            let empty: TsSymbol[] = [];
            let _ = groups.set(subject, empty);
            order.push(subject);
        }
        if let bucket: TsSymbol[] = groups.get(subject) {
            bucket.push(symbol);
        }
    }

    let no_priors: Judgement[] = [];
    let requests: SessionRequest[] = [];
    for (let subject in order) {
        let members: TsSymbol[] = groups.get(subject) ?? [];
        let chunks = (members.length() + session_chunk() - 1) / session_chunk();
        let index = 0;
        while (index < members.length()) {
            let ts_ids: string[] = [];
            let ts_lines: string[] = [];
            let prior_lines: string[] = [];
            let taken = 0;
            while (taken < session_chunk() && index < members.length()) {
                if let member: TsSymbol = members.at(index) {
                    ts_ids.push(member.id);
                    ts_lines.push(ts_line(member));
                    if let before: Revision = revision {
                        for (let judgement in before.judgements.get(member.id) ?? no_priors) {
                            prior_lines.push(prior_line(judgement));
                        }
                    }
                }
                index += 1;
                taken += 1;
            }
            let label = if (chunks > 1) {
                `${subject} (part ${(index + session_chunk() - 1) / session_chunk()} of ${chunks})`
            } else {
                subject
            };
            requests.push(
                SessionRequest {
                    subject: label,
                    ts_ids: ts_ids,
                    ts_lines: ts_lines,
                    prior_lines: prior_lines,
                },
            );
        }
    }
    requests
}

function only_matching(requests: SessionRequest[], only: string) -> SessionRequest[] {
    let wanted = only.trim().to_lower_case();
    if (wanted.length() == 0) {
        return requests;
    }
    let kept: SessionRequest[] = [];
    for (let request in requests) {
        if (request.subject.to_lower_case().includes(wanted)) {
            kept.push(request);
        }
    }
    report_progress(`--only ${only}: ${kept.length()} of ${requests.length()} sessions`);
    kept
}

function baml_finding_names(matrix: SymbolMatrix) -> map<string, string> {
    let names: map<string, string> = {};
    for (let symbol in matrix.baml) {
        let _ = names.set(symbol.id, symbol.id);
    }
    for (let symbol in matrix.baml) {
        claim_name(names, strip_kind_prefix(symbol.id), symbol.id);
    }
    for (let symbol in matrix.baml) {
        claim_name(names, symbol.display, symbol.id);
    }
    names
}

function claim_name(names: map<string, string>, key: string, id: string) -> null {
    if (key.length() == 0) {
        return null;
    }
    match (names.get(key)) {
        null => {
            let _ = names.set(key, id);
        },
        let existing: string => {
            if (existing != id) {
                let _ = names.set(key, "");
            }
        },
    }
    null
}

function resolve_baml_name(names: map<string, string>, named: string) -> string? {
    let out: string? = null;
    if let found: string = names.get(named.trim()) {
        if (found.length() > 0) {
            out = found;
        }
    }
    out
}

function apply_findings(matrix: SymbolMatrix, results: SessionResult[]) -> AlignOutcome {
    let baml_names = baml_finding_names(matrix);
    let ts_index = ts_by_id(matrix);
    let judged: map<string, bool> = {};
    for (let judgement in matrix.judgements) {
        let _ = judged.set(judgement.ts, true);
    }

    let rejected: string[] = [];
    let applied = 0;
    let none: string[] = [];
    for (let result in results) {
        match (result) {
            let failure: PassFailure => {
                matrix.failures.push(failure);
            },
            let answer: Answer => {
                for (let finding in answer.findings) {
                    if (!ts_index.has(finding.ts)) {
                        rejected.push(`${finding.ts} is not a TypeScript symbol`);
                        continue;
                    }
                    if (judged.has(finding.ts)) {
                        rejected.push(`${finding.ts} was already judged`);
                        continue;
                    }
                    let counterparts: string[] = [];
                    let invented = false;
                    for (let named in finding.baml) {
                        match (resolve_baml_name(baml_names, named)) {
                            let id: string => {
                                counterparts.push(id);
                            },
                            null => {
                                rejected.push(`${named} is not a BAML symbol`);
                                invented = true;
                            },
                        }
                    }
                    if (counterparts.length() == 0 && judgement_pairs_verdict(finding.verdict)) {
                        if (!invented) {
                            rejected.push(`${finding.ts} claims a counterpart but names none`);
                        }
                        continue;
                    }
                    let _ = judged.set(finding.ts, true);
                    matrix.judgements.push(
                        Judgement {
                            ts: finding.ts,
                            baml: counterparts,
                            verdict: finding.verdict,
                            basis: "model",
                            confidence: finding.confidence,
                            reason: finding.reason,
                            divergence: finding.divergence,
                            rejected: none,
                            verified: false,
                            example: finding.example,
                        },
                    );
                    applied += 1;
                }
            },
        }
    }

    matrix.counts = recount(matrix);
    AlignOutcome { matrix: matrix, sessions: results.length(), judged: applied, rejected: rejected }
}

function run_sessions(
    box: Toolbox,
    requests: SessionRequest[],
    limit: int,
    baml_names: map<string, string>,
) -> SessionResult[] {
    let session_limit = baml.sync.Semaphore.new(limit) catch (e) {
        baml.errors.InvalidArgument => baml.sys.panic(`session limit must be positive, got ${limit}`),
    };
    let pending = requests.map((request) -> {
        spawn with session_limit { run_session(box, request, baml_names) }
    });
    report_progress(`${requests.length()} sessions, ${limit} at a time`);
    let results: SessionResult[] = [];
    for (let future in pending) {
        results.push(await future);
        if (results.length() % 10 == 0 || results.length() == pending.length()) {
            report_progress(`sessions: ${results.length()}/${pending.length()}`);
        }
    }
    results
}

function align_matrix(
    matrix: SymbolMatrix,
    box: Toolbox,
    revision: Revision?,
    concurrency: int,
    only: string,
) -> AlignOutcome {
    let limit = effective_limit(concurrency);
    check_client();
    let requests = only_matching(session_requests(matrix, revision), only);
    let queued = 0;
    for (let request in requests) {
        queued += request.ts_lines.length();
    }
    let outcome = apply_findings(matrix, run_sessions(box, requests, limit, baml_finding_names(matrix)));
    report_progress(`${outcome.judged} of ${queued} judged, ${outcome.rejected.length()} claims refused`);
    if (outcome.judged < queued) {
        report_progress(`${queued - outcome.judged} symbols were asked about and not answered`);
    }
    if (outcome.matrix.failures.length() > 0) {
        report_progress(`${outcome.matrix.failures.length()} sessions did not come back`);
    }
    sort_judgements(outcome.matrix);
    outcome
}
