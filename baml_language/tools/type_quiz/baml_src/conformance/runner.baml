function seed_used() -> int throws never {
    11
}

function length_used() -> int throws never {
    8
}

function only(question: root.engine.Question) -> root.engine.Case throws never {
    match (question.posed) {
        let case: root.engine.Case => case,
        root.engine.Choice => {
            throw baml.panics.Unreachable {
                message: "a sitting planned from a seed alone puts one program at a time",
            };
        },
    }
}

function planned() -> root.engine.Question[] throws never {
    baml.iter.Range.new(0, length_used())
        .filter_map((i) -> { root.question_at(seed_used(), length_used(), i) })
        .collect()
}

function planning_report() -> string throws never {
    let first = planned();
    let again = planned();
    let counted = root.sitting_length(seed_used(), length_used());
    let past_end = root.question_at(seed_used(), length_used(), length_used()) == null
        && root.prompt_at(seed_used(), length_used(), length_used()) == null;
    `count=${first.length()} reported=${counted} stable=${first == again} past_end=${past_end}`
}

function unverified_items_asked() -> string[] throws never {
    let verified = root.bank.items().filter_map((item) -> {
        if (item.status() is root.engine.Verified) {
            item.id()
        } else {
            null
        }
    });
    planned().filter_map((question) -> {
        if (verified.includes(question.item)) {
            null
        } else {
            question.item
        }
    })
}

function unverified_questions() -> string[] throws never {
    planned().filter_map((question) -> {
        let outcome = root.engine.verify(only(question));
        if (root.engine.agrees(outcome)) {
            null
        } else {
            `${question.item}: ${outcome}`
        }
    })
}

function unreproducible_questions() -> string[] throws never {
    let items = root.bank.items();
    planned().filter_map((question) -> {
        let item = items.find((candidate) -> { candidate.id() == question.item })
            ?? return `${question.item}: no such item`;
        let regenerated = root.engine.generate(item, root.engine.Seed {
            state: question.seed,
        }) ?? return `${question.item}: seed ${question.seed} generates nothing`;
        if (root.engine.cases_of(question.posed) == [regenerated.case]) {
            null
        } else {
            `${question.item}: seed ${question.seed} regenerates a different case`
        }
    })
}

test "sitting: the same seed plans the same questions, and the end is the end" {
    assert.equal(
        planning_report(),
        "count=8 reported=8 stable=true past_end=true",
    )
}

test "sitting: only verified items are asked" {
    assert.equal(unverified_items_asked().join("\n"), "")
}

test "sitting: every case a sitting asks agrees with the compiler" {
    assert.equal(unverified_questions().join("\n"), "")
}

test "sitting: every question can be generated again from its item and seed" {
    assert.equal(unreproducible_questions().join("\n"), "")
}

function prompts_are_bare() -> string throws never {
    let questions = planned();
    let matching = baml.iter.Range.new(0, questions.length()).every((i) -> {
        match (root.prompt_at(seed_used(), length_used(), i)) {
            let prompt: root.engine.Prompt => {
                prompt.program == only(questions[i]).files
                    && prompt.against == null
                    && prompt.item == questions[i].item
                    && prompt.seed == questions[i].seed * 1n
            },
            null => false,
        }
    });
    let fields = root.engine.Prompt.type()
        .as_class()
        ?.fields()
        .map((field) -> { field.name })
        ?? [];
    `matching=${matching} fields=${fields}`
}

test "prompt: the program and where it came from, and nothing else" {
    assert.equal(
        prompts_are_bare(),
        `matching=true fields=["item", "seed", "program", "against"]`,
    )
}

function driven_halves() -> string throws never {
    let asked = root.Asked.type().as_class()?.fields().map((field) -> {
        field.name
    }) ?? [];
    let marked = root.Marked.type().as_class()?.fields().map((field) -> {
        field.name
    }) ?? [];
    `asked=${asked} marked=${marked}`
}

function parsed_step(printed: string) -> root.Step? throws never {
    baml.json.decode<root.Step>(printed) catch_all (e) {
        baml.json.DecodeError => null,
        baml.json.ParseError => null,
    }
}

function driven_first_steps() -> string throws never {
    let opening = parsed_step(root.adaptive_step(11, ""));
    let first = root.next_prompt(root.fresh_profile(), root.engine.default_knobs(), 11, 0);
    let none: string[] = [];
    let programs = match (first) {
        let next: root.Next => root.programs_of(next.prompt),
        null => none,
    };
    let answer = if (programs.length() > 1) {
        "first"
    } else {
        "compiles"
    };
    let after = parsed_step(root.adaptive_step(11, answer));
    let same = match (opening?.asked) {
        let asked: root.Asked => programs.length() > 0 && asked.programs == programs,
        null => false,
    };
    `same_first=${same} opening_marked=${opening?.marked == null} second_marked=${after?.marked != null}`
}

test "driven: the half a learner sees before answering carries only programs" {
    assert.equal(
        driven_halves(),
        `asked=["programs", "teach"] marked=["said", "correct", "points", "compiles", "reported", "because", "difference"]`,
    )
}

test "driven: a step is the sitting's own question, and marks only what was answered" {
    assert.equal(
        driven_first_steps(),
        "same_first=true opening_marked=true second_marked=true",
    )
}

function compiles_by_key(question: root.engine.Question) -> bool throws never {
    root.engine.verdict_kind(only(question).key) == root.engine.VerdictKind.Compiles
}

function said(compiles: bool, reasoning: string, mark: string) -> root.Given throws never {
    root.Given {
        said: if (compiles) { "compiles" } else { "rejected" },
        reasoning,
        mark,
        marked_by: "",
    }
}

function unsure() -> root.Given throws never {
    root.Given {
        said: "unsure",
        reasoning: "",
        mark: "",
        marked_by: "",
    }
}

function answering_report() -> string throws never {
    let questions = planned();
    let indices = baml.iter.Range.new(0, questions.length()).collect();
    let right = indices.every((i) -> {
        match (
            root.answer_at(
                seed_used(),
                length_used(),
                i,
                said(compiles_by_key(questions[i]), "", ""),
            )
        ) {
            let exchange: root.engine.Exchange => {
                exchange.judgement.verdict_correct == true && exchange.question == questions[i]
            },
            null => false,
        }
    });
    let wrong = indices.every((i) -> {
        match (
            root.answer_at(
                seed_used(),
                length_used(),
                i,
                said(!compiles_by_key(questions[i]), "", ""),
            )
        ) {
            let exchange: root.engine.Exchange => exchange.judgement.verdict_correct == false,
            null => false,
        }
    });
    let past_end = root.answer_at(
        seed_used(),
        length_used(),
        length_used(),
        said(true, "", ""),
    ) == null;
    let abstained = match (root.answer_at(seed_used(), length_used(), 0, unsure())) {
        let exchange: root.engine.Exchange => {
            exchange.judgement.verdict_correct == null && exchange.answer.said == null
        },
        null => false,
    };
    `right=${right} wrong=${wrong} past_end=${past_end} abstained=${abstained}`
}

function marking_report() -> string throws never {
    let marks = ["sound", "partial", "wrong", ""];
    let understandings = marks.map((mark) -> {
        match (root.answer_at(seed_used(), length_used(), 0, said(true, "because", mark))) {
            let exchange: root.engine.Exchange => {
                match (exchange.judgement.reasoning) {
                    let reasoning: root.engine.Reasoning => {
                        root.engine.understanding_word(reasoning.understanding)
                    },
                    null => "unmarked",
                }
            },
            null => "no exchange",
        }
    });
    let carried = match (
        root.answer_at(
            seed_used(),
            length_used(),
            0,
            said(true, "because", "sound"),
        )
    ) {
        let exchange: root.engine.Exchange => exchange.answer.reasoning == "because",
        null => false,
    };
    `marks=${understandings} carried=${carried}`
}

test "answer: the key decides, at every question and in both directions" {
    assert.equal(
        answering_report(),
        "right=true wrong=true past_end=true abstained=true",
    )
}

test "answer: every mark the surface offers is understood, and none means none" {
    assert.equal(
        marking_report(),
        `marks=["sound", "partial", "wrong", "unmarked"] carried=true`,
    )
}

function misquoted_compiler() -> string[] throws never {
    let questions = planned();
    baml.iter.Range.new(0, questions.length())
        .filter_map((i) -> {
            let reported = root.compiler_report(seed_used(), length_used(), i)
                ?? return `${i}: nothing reported`;
            let question = questions[i];
            match (only(question).key) {
                let rejected: root.engine.Rejected => {
                    if (reported.compiles) {
                        `${question.item}: keyed rejected, compiler accepted it`
                    } else if (sorted(reported.codes) != sorted(rejected.codes())) {
                        `${question.item}: keyed ${rejected.codes()}, compiler said ${reported.codes}`
                    } else if (reported.messages.length() != reported.codes.length()) {
                        `${question.item}: ${reported.codes.length()} codes but ${reported.messages.length()} messages`
                    } else {
                        null
                    }
                },
                root.engine.Compiles => {
                    if (reported.compiles && reported.codes.length() == 0) {
                        null
                    } else {
                        `${question.item}: keyed compiling, compiler said ${reported.codes}`
                    }
                },
            }
        })
        .collect()
}

function sorted(values: string[]) -> string[] throws never {
    values.slice(0, values.length()).sort_by_key((v) -> { v })
}

test "report: the compiler's own words match the key" {
    assert.equal(misquoted_compiler().join("\n"), "")
}

function question_with(key: root.engine.Verdict) -> root.engine.Question throws never {
    root.engine.Question {
        item: "synthetic",
        seed: 1,
        posed: root.engine.Case {
            files: root.engine.one_file("case.baml", ""),
            key,
            trace: [],
        },
    }
}

function answered(verdict: root.engine.VerdictKind) -> root.engine.Answer throws never {
    root.engine.Answer {
        said: verdict,
        reasoning: "",
    }
}

function judging_is_the_key() -> bool throws never {
    let compiles = question_with(root.engine.Compiles { tests: [] });
    let rejected = question_with(root.engine.Rejected {
        code: "E0001",
        more: [],
        at: root.engine.Region {
            file: "case.baml",
            start: 0,
            end: 1,
        },
    });
    let said_compiles = answered(root.engine.VerdictKind.Compiles);
    let said_rejected = answered(root.engine.VerdictKind.Rejected);
    let no_verdict = root.engine.Answer {
        said: null,
        reasoning: "",
    };
    root.engine.judge(compiles, said_compiles, null).verdict_correct == true
        && root.engine.judge(compiles, said_rejected, null).verdict_correct == false
        && root.engine.judge(rejected, said_compiles, null).verdict_correct == false
        && root.engine.judge(rejected, said_rejected, null).verdict_correct == true
        && root.engine.judge(compiles, no_verdict, null).verdict_correct == null
}

test "judge: the verdict is right exactly when it matches the key, and absent when none was given" {
    assert.is_true(judging_is_the_key())
}

function every_shape() -> root.engine.Transcript throws never {
    let question = question_with(root.engine.Rejected {
        code: "E0068",
        more: ["E0068"],
        at: root.engine.Region {
            file: "case.baml",
            start: 3,
            end: 9,
        },
    });
    let marks: root.engine.Reasoning?[] = [
        root.engine.Reasoning {
            understanding: root.engine.Understanding.Sound,
            marked_by: null,
        },
        root.engine.Reasoning {
            understanding: root.engine.Understanding.Partial,
            marked_by: "a-model",
        },
        root.engine.Reasoning {
            understanding: root.engine.Understanding.Wrong,
            marked_by: null,
        },
        null,
    ];
    root.engine.Transcript {
        built: null,
        mode: root.engine.Mode.Full,
        seed: 7,
        exchanges: marks.map((mark) -> {
            let answer = root.engine.Answer {
                said: root.engine.VerdictKind.Rejected,
                reasoning: "the classes are distinct",
            };
            root.engine.Exchange {
                question,
                answer,
                judgement: root.engine.judge(question, answer, mark),
            }
        }),
        learner: null,
    }
}

function reads_without_learner() -> string throws never {
    let text = `{"mode":"Simple","seed":1,"exchanges":[]}`;
    match (root.engine.decode("older.json", text)) {
        let failed: root.engine.LoadFailed => `failed: ${failed.message}`,
        let transcript: root.engine.Transcript => `learner_absent=${transcript.learner == null}`,
    }
}

test "transcript: one written without a learner model still reads back" {
    assert.equal(reads_without_learner(), "learner_absent=true")
}

function answers_given() -> root.Given[] throws never {
    let marks = ["sound", "partial", "wrong", ""];
    baml.iter.Range.new(0, length_used())
        .map((index) -> {
            if (index % 3 == 2) {
                unsure()
            } else {
                said(
                    index % 2 == 0,
                    `reason ${index}`,
                    marks[index % marks.length()],
                )
            }
        })
        .collect()
}

function download_round_trip() -> string throws never {
    let expected = root.sitting_of(seed_used(), length_used(), true, answers_given());
    let text = root.sitting_json(seed_used(), length_used(), true, answers_given());
    let back = baml.json.decode<root.engine.Transcript>(text) catch_all (e) {
        baml.json.ParseError => {
            return "parsing threw";
        },
        baml.json.DecodeError => {
            return `decoding threw on ${text}`;
        },
    };
    if (back == expected) {
        "identical"
    } else {
        "differs"
    }
}

function score_matches_the_sitting() -> bool throws never {
    root.sitting_score(seed_used(), length_used(), true, answers_given())
        == root.engine.tally(
            root.sitting_of(seed_used(), length_used(), true, answers_given()),
        )
}

test "download: the JSON a learner takes away is what review reads back" {
    assert.equal(download_round_trip(), "identical")
}

test "download: the score shown is the engine's count of the same sitting" {
    assert.is_true(score_matches_the_sitting())
}

function scratch(tag: string) -> string throws never {
    `.type-quiz-scratch-${baml.sys.pid()}-${tag}`
}

function clean_up(dir: string) -> void throws never {
    baml.fs.remove_dir_all(dir) catch (e) {
        baml.errors.Io => {},
    };
}

function disk_round_trip() -> string throws never {
    let dir = scratch("disk");
    clean_up(dir);
    let one = every_shape();
    let report = match (root.engine.save(one, dir)) {
        let failed: root.engine.SaveFailed => `saving failed: ${failed.message}`,
        let saved: root.engine.Saved => {
            match (root.engine.load(saved.path)) {
                let load_failed: root.engine.LoadFailed => {
                    `loading failed: ${load_failed.message}`
                },
                let loaded: root.engine.Loaded => `same=${loaded.transcript == one}`,
            }
        },
    };
    clean_up(dir);
    report
}

function review_round_trip() -> string throws never {
    let dir = scratch("review");
    clean_up(dir);
    let transcript = root.sitting_of(seed_used(), length_used(), false, answers_given());
    let report = match (root.engine.save(transcript, dir)) {
        let failed: root.engine.SaveFailed => `saving failed: ${failed.message}`,
        let saved: root.engine.Saved => root.review(saved.path),
    };
    clean_up(dir);
    report
}

function missing_file_is_reported() -> bool throws never {
    root
        .review(`${scratch("missing")}/not-here.json`)
        .starts_with("could not read")
}

test "download: a sitting survives the trip to disk" {
    assert.equal(disk_round_trip(), "same=true")
}

test "review: a sat sitting reads back with its cases unchanged" {
    assert.is_true(
        review_round_trip().includes("every case still behaves as recorded"),
    )
}

test "review: a missing file is reported, not thrown" {
    assert.is_true(missing_file_is_reported())
}

function tally_report() -> string throws never {
    let score = root.engine.tally(every_shape());
    `asked=${score.asked} committed=${score.committed} right=${score.answers_right} sound=${score.sound} partial=${score.partial} wrong=${score.wrong} unmarked=${score.unmarked}`
}

test "transcript: a sitting counts up" {
    assert.equal(
        tally_report(),
        "asked=4 committed=4 right=4 sound=1 partial=1 wrong=1 unmarked=1",
    )
}
