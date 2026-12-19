function bank_items() -> root.engine.Item[] throws never {
    root.bank.items()
}

function question_at(seed: int, length: int, index: int) -> root.engine.Question? throws never {
    root.engine.question_at(
        bank_items(),
        root.engine.seed_from(seed),
        root.bank.default_weights(),
        length,
        root.bank.default_budget(),
        index,
    )
}

function sitting_length(seed: int, length: int) -> int throws never {
    root.engine
        .plan(
            bank_items(),
            root.engine.seed_from(seed),
            root.bank.default_weights(),
            length,
            root.bank.default_budget(),
        )
        .length()
}

function prompt_at(seed: int, length: int, index: int) -> root.engine.Prompt? throws never {
    let question = question_at(seed, length, index) ?? return null;
    root.engine.prompt_of(question)
}

class Given {
    said: string,
    reasoning: string,
    mark: string,
    marked_by: string,
}

function said_given(given: Given) -> root.engine.Said? throws never {
    root.engine.said_of(given.said)
}

function marked_given(given: Given) -> root.engine.Reasoning? throws never {
    let understanding = if (given.mark == "") {
        return null;
    } else if (given.mark == "sound") {
        root.engine.Understanding.Sound
    } else if (given.mark == "partial") {
        root.engine.Understanding.Partial
    } else if (given.mark == "wrong") {
        root.engine.Understanding.Wrong
    } else {
        throw baml.panics.Unreachable {
            message: `no such mark: ${given.mark}`,
        };
    };
    let marked_by = if (given.marked_by == "") {
        null
    } else {
        given.marked_by
    };
    root.engine.Reasoning {
        understanding,
        marked_by,
    }
}

function answer_at(seed: int, length: int, index: int, given: Given) -> root.engine.Exchange?
    throws never
{
    let question = question_at(seed, length, index) ?? return null;
    exchange_of(question, given)
}

function exchange_of(question: root.engine.Question, given: Given) -> root.engine.Exchange
    throws never
{
    let answer = root.engine.Answer {
        said: said_given(given),
        reasoning: given.reasoning,
    };
    root.engine.Exchange {
        question,
        answer,
        judgement: root.engine.judge(question, answer, marked_given(given)),
    }
}

function mode_of(full: bool) -> root.engine.Mode throws never {
    if (full) {
        root.engine.Mode.Full
    } else {
        root.engine.Mode.Simple
    }
}

function sitting_of(seed: int, length: int, full: bool, answers: Given[]) -> root.engine.Transcript
    throws never
{
    let exchanges = baml.iter.Range.new(0, answers.length())
        .filter_map((index) -> {
            answer_at(seed, length, index, answers[index])
        })
        .collect();
    root.engine.Transcript {
        mode: mode_of(full),
        seed,
        exchanges,
        learner: null,
        built: null,
    }
}

function sitting_score(seed: int, length: int, full: bool, answers: Given[]) -> root.engine.Score
    throws never
{
    root.engine.tally(sitting_of(seed, length, full, answers))
}

function compiler_report(seed: int, length: int, index: int) -> root.engine.Reported? throws never {
    let question = question_at(seed, length, index) ?? return null;
    match (question.posed) {
        let case: root.engine.Case => root.engine.report(case),
        root.engine.Choice => {
            throw baml.panics.Unreachable {
                message: "a sitting planned from a seed alone puts one program at a time",
            };
        },
    }
}

function error_json(message: string) -> string throws never {
    baml.json.stringify({ "error": message }) catch_all (e) {
        baml.json.SerializationError => `{"error":"unserializable"}`,
    }
}

function sitting_json(seed: int, length: int, full: bool, answers: Given[]) -> string throws never {
    baml.json.stringify(sitting_of(seed, length, full, answers)) catch_all (e) {
        baml.json.SerializationError => error_json(`${e}`),
    }
}

function review(path: string) -> string throws never {
    match (root.engine.load(path)) {
        let failed: root.engine.LoadFailed => `could not read ${failed.path}: ${failed.message}`,
        let loaded: root.engine.Loaded => read_back(loaded.transcript),
    }
}

function read_back(transcript: root.engine.Transcript) -> string throws never {
    let score = root.engine.tally(transcript);
    let stale = transcript.exchanges.flat_map((exchange) -> {
        root.engine
            .cases_of(exchange.question.posed)
            .filter_map((case) -> {
                let outcome = root.engine.verify(case);
                if (root.engine.agrees(outcome)) {
                    null
                } else {
                    `  ${exchange.question.item} (seed ${exchange.question.seed}): ${outcome}`
                }
            })
    });
    let standing = if (stale.length() == 0) {
        "every case still behaves as recorded"
    } else {
        `cases that no longer behave as recorded:\n${stale.join("\n")}`
    };
    let learned = match (transcript.learner) {
        let learned: root.engine.Learned => concluded(learned),
        null => "",
    };
    let built = match (transcript.built) {
        let commit: string => `\nsat against the bank built at ${commit}`,
        null => "",
    };
    `${score.answers_right} of ${score.asked} answers right; reasoning ${score.sound} sound, ${score.partial} partial, ${score.wrong} wrong, ${score.unmarked} unmarked\n${standing}${learned}${built}`
}

function concluded(learned: root.engine.Learned) -> string throws never {
    let standing = root.engine.standing(learned.profile, learned.knobs);
    let shaky = standing.shaky.slice(0, 5).join(", ");
    let suspected = standing.suspected ?? "none";
    `\nmastered ${standing.mastered.length()} of ${learned.profile.skills.length()} rules, ended ${standing.why}; shakiest: ${shaky}; reasoning suspected of: ${suspected}`
}

function fresh_profile() -> root.engine.Profile throws never {
    root.engine.fresh(
        root.bank.rule_orders(4),
        root.bank.models().map((model) -> { model.id }),
    )
}

function state_of(seed: bigint) -> int throws never {
    seed.to_int() catch (e) {
        baml.errors.InvalidArgument => {
            throw baml.panics.Unreachable {
                message: `${seed} is not a stream state`,
            };
        },
    }
}

function item_named(item: string) -> root.engine.Item throws never {
    bank_items().find((candidate) -> { candidate.id() == item })
        ?? throw baml.panics.Unreachable {
            message: `no item called ${item}`,
        }
}

function candidate_of(item: string, seed: bigint) -> root.engine.Candidate? throws never {
    let found = bank_items().find((candidate) -> { candidate.id() == item }) ?? return null;
    root.engine.generate(found, root.engine.Seed {
        state: state_of(seed),
    })
}

function tracer_rules(posed: root.engine.Posed) -> string[] throws never {
    root.bank.without_site_rules(root.engine.rules_of(posed))
}

class Next {
    prompt: root.engine.Prompt,
    teach: root.engine.Rule?,
}

function next_prompt(
    profile: root.engine.Profile,
    knobs: root.engine.Knobs,
    session: int,
    step: int,
) -> Next? throws never {
    let seed = root.engine.seed_for(`mastery/${session}`, step);
    let streams = root.engine.split(seed);
    let verified = bank_items().filter((item) -> { item.status() is root.engine.Verified });
    let drawn = root.engine.batch(
        verified,
        streams.left,
        root.bank.default_weights(),
        root.bank.default_budget(),
    );
    let chosen = root.engine.choose(profile, knobs, drawn, streams.right) ?? return null;
    let put = root.engine.put_drawn(
        knobs,
        item_named(chosen.item),
        chosen.seed,
        chosen.candidate,
    );
    let question = root.engine.Question {
        item: chosen.item,
        seed: chosen.seed.state,
        posed: put.posed,
    };
    let held = tracer_rules(put.posed);
    let teach = match (root.engine.to_teach(profile)) {
        let name: string => {
            root.bank.rules().find((rule) -> {
                rule.name == name && held.includes(name)
            })
        },
        null => null,
    };
    Next {
        prompt: root.engine.prompt_of(question),
        teach,
    }
}

function case_at(item: string, seed: bigint) -> root.engine.Candidate throws never {
    candidate_of(item, seed)
        ?? throw baml.panics.Unreachable {
            message: `no case for ${item} at seed ${seed}`,
        }
}

function put_at(knobs: root.engine.Knobs, item: string, seed: bigint) -> root.engine.Put
    throws never
{
    let found = item_named(item);
    let state = root.engine.Seed {
        state: state_of(seed),
    };
    let candidate = root.engine.generate(found, state)
        ?? throw baml.panics.Unreachable {
            message: `no case for ${item} at seed ${seed}`,
        };
    root.engine.put_drawn(knobs, found, state, candidate)
}

class Judged {
    put: root.engine.Put,
    exchange: root.engine.Exchange,
}

function judged(knobs: root.engine.Knobs, item: string, seed: bigint, given: Given) -> Judged
    throws never
{
    let put = put_at(knobs, item, seed);
    let question = root.engine.Question {
        item,
        seed: state_of(seed),
        posed: put.posed,
    };
    Judged {
        put,
        exchange: exchange_of(question, given),
    }
}

function observe_judged(
    profile: root.engine.Profile,
    knobs: root.engine.Knobs,
    judgement: Judged,
) -> root.engine.Profile throws never {
    root.engine.observe(profile, knobs, root.engine.Observed {
        item: judgement.exchange.question.item,
        rules: tracer_rules(judgement.put.posed),
        traps: judgement.put.traps,
        verdict: judgement.exchange.judgement.verdict_correct,
    })
}

function observe_answer(
    profile: root.engine.Profile,
    knobs: root.engine.Knobs,
    item: string,
    seed: bigint,
    given: Given,
) -> root.engine.Profile throws never {
    observe_judged(profile, knobs, judged(knobs, item, seed, given))
}

class Taken {
    item: string,
    seed: bigint,
    given: Given,
}

class Answered {
    profile: root.engine.Profile,
    exchange: root.engine.Exchange,
    revealed: root.engine.Revealed,
    points: int,
}

function answer_case(
    profile: root.engine.Profile,
    knobs: root.engine.Knobs,
    item: string,
    seed: bigint,
    given: Given,
) -> Answered throws never {
    let judgement = judged(knobs, item, seed, given);
    Answered {
        profile: observe_judged(profile, knobs, judgement),
        exchange: judgement.exchange,
        revealed: root.engine.reveal(judgement.put.posed),
        points: root.engine.points_for(knobs, judgement.exchange.judgement.verdict_correct),
    }
}

function replay(knobs: root.engine.Knobs, taken: Taken[]) -> root.engine.Profile throws never {
    taken.reduce(
        (profile, t) -> { observe_answer(profile, knobs, t.item, t.seed, t.given) },
        fresh_profile(),
    )
}

function adaptive_sitting(
    session: int,
    full: bool,
    knobs: root.engine.Knobs,
    taken: Taken[],
    built: string?,
) -> root.engine.Transcript throws never {
    root.engine.Transcript {
        mode: mode_of(full),
        seed: session,
        exchanges: taken.map((t) -> { judged(knobs, t.item, t.seed, t.given).exchange }),
        learner: root.engine.Learned {
            knobs,
            profile: replay(knobs, taken),
        },
        built,
    }
}

function adaptive_json(
    session: int,
    full: bool,
    knobs: root.engine.Knobs,
    taken: Taken[],
    built: string?,
) -> string throws never {
    baml.json.stringify(adaptive_sitting(session, full, knobs, taken, built)) catch_all (e) {
        baml.json.SerializationError => error_json(`${e}`),
    }
}

class Asked {
    programs: string[],
    teach: string,
}

class Marked {
    said: string,
    correct: bool?,
    points: int,
    compiles: bool[],
    reported: string[],
    because: string[],
    difference: string,
}

class Ended {
    why: string,
    steps: int,
    committed: int,
    right: int,
    mastered: string[],
    shaky: string[],
    commits_unsure: float?,
    withheld: float,
    suspected: string?,
}

class Step {
    step: int,
    marked: Marked?,
    asked: Asked?,
    ended: Ended?,
}

class Driven {
    taken: Taken[],
    profile: root.engine.Profile,
}

function answers_of(answers: string) -> string[] throws never {
    answers
        .split(",")
        .filter((word) -> { word.trim() != "" })
        .map((word) -> { word.trim() })
}

function driven(session: int, answers: string) -> Driven throws never {
    let knobs = root.engine.default_knobs();
    let taken: Taken[] = [];
    let profile = answers_of(answers).reduce(
        (carried, said) -> {
            let next = next_prompt(carried, knobs, session, taken.length())
                ?? throw baml.panics.Unreachable {
                    message: `the sitting from ${session} has no question ${taken.length()}`,
                };
            let given = Given {
                said,
                reasoning: "",
                mark: "",
                marked_by: "",
            };
            taken.push(Taken {
                item: next.prompt.item,
                seed: next.prompt.seed,
                given,
            });
            observe_answer(carried, knobs, next.prompt.item, next.prompt.seed, given)
        },
        fresh_profile(),
    );
    Driven { taken, profile }
}

function programs_of(prompt: root.engine.Prompt) -> string[] throws never {
    let shown = [prompt.program];
    match (prompt.against) {
        let second: map<string, string> => shown.push(second),
        null => {},
    }
    shown.map((files) -> { root.engine.source_of(files) })
}

function marked_last(knobs: root.engine.Knobs, taken: Taken[]) -> Marked? throws never {
    let last = taken.at(-1) ?? return null;
    let judgement = judged(knobs, last.item, last.seed, last.given);
    let revealed = root.engine.reveal(judgement.put.posed);
    Marked {
        said: last.given.said,
        correct: judgement.exchange.judgement.verdict_correct,
        points: root.engine.points_for(knobs, judgement.exchange.judgement.verdict_correct),
        compiles: revealed.programs.map((program) -> { program.compiles }),
        reported: revealed.programs.map((program) -> {
            let said = program.reported.codes.concat(program.reported.messages);
            said.join("; ")
        }),
        because: revealed.shared.map((claim) -> { claim.instance }),
        difference: revealed.difference,
    }
}

function why_said(why: root.engine.Why) -> string throws never {
    match (why) {
        root.engine.Why.Continue => "continue",
        root.engine.Why.Mastered => "mastered",
        root.engine.Why.Budget => "budget",
        root.engine.Why.Stalled => "stalled",
    }
}

function adaptive_step(session: int, answers: string) -> string throws never {
    let knobs = root.engine.default_knobs();
    let sat = driven(session, answers);
    let standing = root.engine.standing(sat.profile, knobs);
    let over = standing.why != root.engine.Why.Continue;
    let asked = if (over) {
        null
    } else {
        let next = next_prompt(sat.profile, knobs, session, sat.taken.length());
        match (next) {
            let ask: Next => {
                Asked {
                    programs: programs_of(ask.prompt),
                    teach: match (ask.teach) {
                        let rule: root.engine.Rule => rule.statement(),
                        null => "",
                    },
                }
            },
            null => null,
        }
    };
    let step = Step {
        step: sat.taken.length(),
        marked: marked_last(knobs, sat.taken),
        asked,
        ended: if (over) {
            Ended {
                why: why_said(standing.why),
                steps: sat.profile.step,
                committed: sat.profile.committed,
                right: sat.profile.right,
                mastered: standing.mastered,
                shaky: standing.shaky,
                commits_unsure: standing.commits_unsure,
                withheld: standing.withheld,
                suspected: standing.suspected,
            }
        } else {
            null
        },
    };
    baml.json.stringify(step) catch_all (e) {
        baml.json.SerializationError => error_json(`${e}`),
    }
}

function adaptive_record(session: int, answers: string) -> string throws never {
    let knobs = root.engine.default_knobs();
    adaptive_json(session, false, knobs, driven(session, answers).taken, null)
}

function describe_model(id: string) -> string? throws never {
    root.bank.models().find((model) -> {
        model.id == id
    })?.description
}
