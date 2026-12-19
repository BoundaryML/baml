type Learner = (root.engine.Put) -> string throws never;

function key_compiles(case: root.engine.Case) -> bool throws never {
    root.engine.verdict_kind(case.key) == root.engine.VerdictKind.Compiles
}

function right_word(put: root.engine.Put) -> string throws never {
    match (put.posed) {
        let case: root.engine.Case => {
            if (key_compiles(case)) {
                "compiles"
            } else {
                "rejected"
            }
        },
        let choice: root.engine.Choice => {
            if (choice.second_compiles()) {
                "second"
            } else {
                "first"
            }
        },
    }
}

function wrong_word(put: root.engine.Put) -> string throws never {
    match (put.posed) {
        let case: root.engine.Case => {
            if (key_compiles(case)) {
                "rejected"
            } else {
                "compiles"
            }
        },
        let choice: root.engine.Choice => {
            if (choice.second_compiles()) {
                "first"
            } else {
                "second"
            }
        },
    }
}

function expert(put: root.engine.Put) -> string throws never {
    right_word(put)
}

function silent(put: root.engine.Put) -> string throws never {
    "unsure"
}

function typescripter(put: root.engine.Put) -> string throws never {
    if (put.traps.includes("typescript")) {
        wrong_word(put)
    } else {
        right_word(put)
    }
}

function parity(put: root.engine.Put) -> string throws never {
    let shown = root.engine.cases_of(put.posed);
    let bytes = shown.at(0)?.files?.get("case.baml")?.length() ?? 0;
    if (bytes % 2 == 0) {
        right_word(put)
    } else {
        wrong_word(put)
    }
}

function beginner(put: root.engine.Put) -> string throws never {
    if (root.tracer_rules(put.posed).length() <= 1) {
        right_word(put)
    } else {
        "unsure"
    }
}

class Sat {
    profile: root.engine.Profile,
    standing: root.engine.Standing,
    served: string[],
    taken: root.Taken[],
    taught: int,
    taught_off_point: int,
    choices: int,
}

function sit(learner: Learner, knobs: root.engine.Knobs, session: int) -> Sat throws never {
    let start = root.fresh_profile();
    sit_from(learner, knobs, session, start, 0, [], 0, 0, 0)
}

function sit_from(
    learner: Learner,
    knobs: root.engine.Knobs,
    session: int,
    profile: root.engine.Profile,
    step: int,
    taken: root.Taken[],
    taught: int,
    taught_off_point: int,
    choices: int,
) -> Sat throws never {
    let served = taken.map((t) -> { t.item });
    let standing = root.engine.standing(profile, knobs);
    if (standing.why != root.engine.Why.Continue) {
        return Sat {
            profile,
            standing,
            served,
            taken,
            taught,
            taught_off_point,
            choices,
        };
    }
    let next = root.next_prompt(profile, knobs, session, step)
        ?? return Sat {
            profile,
            standing,
            served,
            taken,
            taught,
            taught_off_point,
            choices,
        };
    let put = root.put_at(knobs, next.prompt.item, next.prompt.seed);
    let chosen_now = if (put.posed is root.engine.Choice) {
        1
    } else {
        0
    };
    let off_point = match (next.teach) {
        let rule: root.engine.Rule => {
            if (root.tracer_rules(put.posed).includes(rule.name)) {
                0
            } else {
                1
            }
        },
        null => 0,
    };
    let taught_now = if (next.teach != null) { 1 } else { 0 };
    let given = root.Given {
        said: learner(put),
        reasoning: "",
        mark: "",
        marked_by: "",
    };
    let after = root.observe_answer(profile, knobs, next.prompt.item, next.prompt.seed, given);
    let kept = root.Taken {
        item: next.prompt.item,
        seed: next.prompt.seed,
        given,
    };
    sit_from(
        learner,
        knobs,
        session,
        after,
        step + 1,
        taken.concat([kept]),
        taught + taught_now,
        taught_off_point + off_point,
        choices + chosen_now,
    )
}

function expert_report_over(sessions: int[]) -> string throws never {
    let knobs = root.engine.default_knobs();
    let sittings = sessions.map((session) -> { sit(expert, knobs, session) });
    let steps = sittings.map((sat) -> { `${sat.standing.why}:${sat.profile.step}` });
    let certified = steps
        .filter((step) -> { step.starts_with("Mastered") })
        .length();
    let first = sittings.at(0)
        ?? throw baml.panics.Unreachable {
            message: "a certification report over no sittings",
        };
    `certified=${certified} of ${sessions.length()} steps=${steps} withheld=${first.standing.withheld} suspected=${first.standing.suspected ?? "none"}`
}

function practice_report() -> string throws never {
    let knobs = root.engine.default_knobs();
    let certified = sit(expert, knobs, 1);
    let count = certified.profile.step + 10;
    let practised = sit(
        expert,
        root.engine.Knobs {
            ...knobs,
            practice: true,
            budget: count,
        },
        1,
    );
    `certified=${certified.standing.why} practised=${practised.standing.why} asked_all=${practised.profile.step == count}`
}

function silent_report() -> string throws never {
    let sat = sit(silent, root.engine.default_knobs(), 2);
    let commits = sat.standing.commits_unsure ?? 1.0;
    `why=${sat.standing.why} mastered=${sat.standing.mastered.length()} committed=${sat.profile.committed} commits_unsure=${hundredths(commits)}`
}

function information_report() -> string throws never {
    let profile = root.fresh_profile();
    let knobs = root.engine.default_knobs();
    let a = profile.skills.at(0)?.rule ?? return "no skills";
    let b = profile.skills.at(1)?.rule ?? return "one skill";
    let once = root.engine.information(profile, knobs, [a], 0);
    let twice = root.engine.information(profile, knobs, [a, a], 0);
    let apart = root.engine.information(profile, knobs, [a, b], 0);
    `once=${hundredths(once)} twice=${hundredths(twice)} apart=${hundredths(apart)} deeper=${twice > apart}`
}

test "information: a rule met twice is worth more than two rules met once" {
    assert.equal(
        information_report(),
        "once=34 twice=37 apart=28 deeper=true",
    )
}

function hundredths(x: float) -> int throws never {
    (x * 100.0).iround() catch (e) {
        baml.errors.InvalidArgument => 0,
    }
}

function strict_knobs(knobs: root.engine.Knobs) -> root.engine.Knobs throws never {
    root.engine.Knobs {
        ...knobs,
        strict: true,
        budget: 200,
    }
}

function coverage_report() -> string throws never {
    let knobs = root.engine.default_knobs();
    let loose = sit(expert, knobs, 3);
    let strict = sit(expert, strict_knobs(knobs), 3);
    let uncertified = strict.profile.skills
        .filter((skill) -> {
            root.engine.logistic(
                root.engine.floor_of(strict.profile, strict_knobs(knobs), skill),
            ) < knobs.target
        })
        .length();
    `loose_first=${loose.profile.step <= strict.profile.step} loose_done=${loose.standing.why} loose_steps=${loose.profile.step} strict_done=${strict.standing.why} strict_steps=${strict.profile.step} uncertified=${uncertified} rules=${strict.profile.skills.length()}`
}

function escalation_report() -> string throws never {
    escalation_of(expert)
}

function beginner_escalation_report() -> string throws never {
    escalation_of(beginner)
}

function escalation_of(learner: Learner) -> string throws never {
    let knobs = root.engine.default_knobs();
    let sat = sit(learner, knobs, 3);
    let chances: int[] = [];
    let depths: int[] = [];
    let profile = sat.taken.reduce(
        (carried, t) -> {
            let put = root.put_at(knobs, t.item, t.seed);
            let rules = root.tracer_rules(put.posed);
            chances.push(hundredths(
                root.engine.predict(carried, knobs, rules, put.traps.length()),
            ));
            depths.push(rules.length());
            root.observe_answer(carried, knobs, t.item, t.seed, t.given)
        },
        root.fresh_profile(),
    );
    let n = depths.length();
    let opening = mean_of(depths.slice(0, 20.min(n)));
    let closing = mean_of(depths.slice((n - 20).max(0), n));
    let spread = [1, 2, 3, 4, 5].map((d) -> {
        `${d}:${depths.filter((got) -> {
            got == d
        }).length()}`
    });
    `steps=${n} depth_first20=${opening} depth_last20=${closing} spread=${spread} chance_last20=${mean_of(chances.slice((n - 20).max(0), n))}`
}

function repetition_report() -> string throws never {
    let sat = sit(expert, root.engine.default_knobs(), 3);
    let counts: map<string, int> = {};
    for (let item in sat.served) {
        counts.set(item, (counts.get(item) ?? 0) + 1);
    }
    let top = counts
        .keys()
        .collect()
        .sort_by_key((item) -> { 0 - (counts.get(item) ?? 0) })
        .slice(0, 5)
        .map((item) -> {
            `${item.replace("flow/", "")}=${counts.get(item) ?? 0}`
        });
    `steps=${sat.served.length()} distinct=${counts.length()} top=${top}`
}

test "learner: the same item comes round again and again" {
    assert.equal(
        repetition_report(),
        `steps=76 distinct=37 top=["carried_2=5", "two_recursions=4", "unknown_holds=4", "carried_3=4", "param_contravariant=4"]`,
    )
}

function mean_of(values: int[]) -> int throws never {
    if (values.length() == 0) {
        return 0;
    }
    let total = values.reduce((acc, v) -> { acc + v }, 0);
    percent_of(total, values.length())
}

test "learner: a learner of the axioms is not marched into depth" {
    assert.equal(
        beginner_escalation_report(),
        `steps=140 depth_first20=120 depth_last20=160 spread=["1:107", "2:21", "3:7", "4:5", "5:0"] chance_last20=6375`,
    )
}

test "learner: the questions stop getting harder once the bank runs out of depth" {
    assert.equal(
        escalation_report(),
        `steps=76 depth_first20=135 depth_last20=135 spread=["1:54", "2:9", "3:8", "4:4", "5:1"] chance_last20=8650`,
    )
}

function leading(profile: root.engine.Profile) -> string throws never {
    profile.suspicions
        .slice(0, profile.suspicions.length())
        .sort_by_key((s) -> { 0.0 - root.engine.suspicion_z(s) })
        .map((s) -> {
            `${s.model}=${tenths(root.engine.suspicion_z(s))}`
        })
        .join(",")
}

function tenths(x: float) -> int throws never {
    (x * 10.0).iround() catch (e) {
        baml.errors.InvalidArgument => 0,
    }
}

function typescripter_report() -> string throws never {
    let sat = sit(typescripter, root.engine.default_knobs(), 4);
    let named = sat.standing.suspected ?? "none";
    `suspected=${named} leading=${leading(sat.profile)} taught=${sat.taught > 0} on_point=${sat.taught_off_point == 0} both_kinds=${sat.choices > 0 && sat.choices < sat.profile.step}`
}

function mean_offset(sat: Sat, variance_rules: bool) -> int throws never {
    let offsets = sat.profile.skills
        .filter((skill) -> {
            skill.rule.starts_with("variance/") == variance_rules
        })
        .map((skill) -> { skill.offset });
    if (offsets.length() == 0) {
        return 0;
    }
    hundredths(
        offsets.reduce((acc, offset) -> { acc + offset }, 0.0) / (offsets.length() * 1.0),
    )
}

function beginner_report() -> string throws never {
    let sat = sit(beginner, root.engine.default_knobs(), 5);
    let variance = sat.standing.mastered.filter((rule) -> { rule.starts_with("variance/") });
    `certified=${sat.standing.why == root.engine.Why.Mastered} variance_mastered=${variance.length()} axioms_above_variance=${mean_offset(sat, false) > mean_offset(sat, true)} withheld_some=${sat.standing.withheld > 0.0}`
}

test "learner: certifying a perfect learner costs 76 to 132 questions over sessions 1 to 6, and one does not finish" {
    assert.equal(
        expert_report_over([1, 2, 3, 4, 5, 6]),
        `certified=5 of 6 steps=["Mastered:132", "Budget:140", "Mastered:76", "Mastered:108", "Mastered:124", "Mastered:115"] withheld=0.0 suspected=none`,
    )
}

test "learner: certifying a perfect learner costs 88 to 113 questions over sessions 7 to 12, and two do not finish" {
    assert.equal(
        expert_report_over([7, 8, 9, 10, 11, 12]),
        `certified=4 of 6 steps=["Budget:140", "Mastered:113", "Mastered:88", "Mastered:104", "Mastered:103", "Budget:140"] withheld=0.0 suspected=none`,
    )
}

test "learner: practice asks its count and stops nowhere else" {
    assert.equal(
        practice_report(),
        "certified=Mastered practised=Budget asked_all=true",
    )
}

test "learner: a learner who never commits is never certified" {
    assert.equal(
        silent_report(),
        "why=Stalled mastered=0 committed=0 commits_unsure=2",
    )
}

test "learner: strict coverage costs no fewer questions than an overall picture" {
    assert.equal(
        coverage_report(),
        "loose_first=true loose_done=Mastered loose_steps=76 strict_done=Mastered strict_steps=76 uncertified=0 rules=33",
    )
}

function parity_report() -> string throws never {
    let sat = sit(parity, root.engine.default_knobs(), 10);
    let commits = sat.standing.commits_unsure ?? 0.0;
    `suspected=${sat.standing.suspected ?? "none"} why=${sat.standing.why} commits_unsure=${hundredths(commits)} leading=${leading(sat.profile)}`
}

test "learner: answering by an unrelated bit is suspected of no model" {
    assert.equal(
        parity_report(),
        "suspected=none why=Budget commits_unsure=97 leading=covariant=18,typescript=17,structural=12,spelling=6,shape=5,bounds=-9",
    )
}

test "learner: reasoning as TypeScript does is found out as TypeScript" {
    assert.equal(
        typescripter_report(),
        "suspected=typescript leading=typescript=59,bounds=20,structural=-5,covariant=-6,shape=-17,spelling=-23 taught=true on_point=true both_kinds=true",
    )
}

test "learner: knowing only the axioms tells the axioms apart from the rest" {
    assert.equal(
        beginner_report(),
        "certified=false variance_mastered=0 axioms_above_variance=true withheld_some=true",
    )
}

function points_follow_the_bar() -> bool throws never {
    [0.5, 0.67, 0.75, 0.8].every((bar) -> {
        let p = root.engine.points(root.engine.Knobs {
            ...root.engine.default_knobs(),
            bar,
        });
        let below = (bar - 0.05) * p.right * 1.0 + (1.05 - bar) * p.wrong * 1.0;
        let above = (bar + 0.05) * p.right * 1.0 + (0.95 - bar) * p.wrong * 1.0;
        below < p.unsure * 1.0 && above > p.unsure * 1.0
    })
}

test "points: answering beats abstaining exactly above the bar" {
    assert.is_true(points_follow_the_bar())
}

function profile_round_trip() -> string throws never {
    let sat = sit(
        typescripter,
        root.engine.Knobs {
            ...root.engine.default_knobs(),
            budget: 12,
        },
        6,
    );
    let text = baml.json.stringify(sat.profile) catch_all (e) {
        baml.json.SerializationError => {
            return "serialize threw";
        },
    };
    let back = baml.json.decode<root.engine.Profile>(text) catch_all (e) {
        baml.json.ParseError => {
            return "parse threw";
        },
        baml.json.DecodeError => {
            return `decode threw on ${text}`;
        },
    };
    if (back == sat.profile) {
        "identical"
    } else {
        "differs"
    }
}

function sitting_is_deterministic() -> bool throws never {
    let knobs = root.engine.Knobs {
        ...root.engine.default_knobs(),
        budget: 15,
    };
    sit(typescripter, knobs, 7).served == sit(typescripter, knobs, 7).served
}

function replay_matches() -> bool throws never {
    let knobs = root.engine.Knobs {
        ...root.engine.default_knobs(),
        budget: 12,
    };
    let sat = sit(typescripter, knobs, 6);
    let marked = sat.taken.map((t) -> {
        root.Taken {
            ...t,
            given: root.Given {
                ...t.given,
                reasoning: "because",
                mark: "sound",
            },
        }
    });
    root.replay(knobs, sat.taken) == sat.profile && root.replay(knobs, marked) == sat.profile
}

function word_for(verdict_correct: bool?) -> string throws never {
    match (verdict_correct) {
        let right: bool => {
            if (right) {
                "right"
            } else {
                "wrong"
            }
        },
        null => "withheld",
    }
}

function answered_report() -> string throws never {
    let knobs = root.engine.default_knobs();
    let profile = root.fresh_profile();
    let next = root.next_prompt(profile, knobs, 8, 0) ?? return "nothing to ask";
    let item = next.prompt.item;
    let seed = next.prompt.seed;
    let put = root.put_at(knobs, item, seed);
    let answers = [
        root.Given {
            said: right_word(put),
            reasoning: "",
            mark: "",
            marked_by: "",
        },
        root.Given {
            said: wrong_word(put),
            reasoning: "",
            mark: "",
            marked_by: "",
        },
        root.Given {
            said: "unsure",
            reasoning: "",
            mark: "",
            marked_by: "",
        },
    ];
    let answered = answers.map((given) -> {
        root.answer_case(profile, knobs, item, seed, given)
    });
    let marks = answered.map((a) -> { word_for(a.exchange.judgement.verdict_correct) });
    let points = answered.map((a) -> { a.points });
    let profiles = baml.iter.Range.new(0, answers.length()).every((i) -> {
        answered[i].profile == root.observe_answer(profile, knobs, item, seed, answers[i])
    });
    let compiler = answered.every((a) -> {
        a.revealed.programs.every((program) -> {
            program.compiles == program.reported.compiles
        })
    });
    `marks=${marks} points=${points} profiles=${profiles} compiler=${compiler}`
}

function adaptive_round_trip() -> string throws never {
    let knobs = root.engine.Knobs {
        ...root.engine.default_knobs(),
        budget: 12,
        contrast: 1.0,
    };
    let sat = sit(typescripter, knobs, 9);
    let expected = root.adaptive_sitting(9, false, knobs, sat.taken, "test-build");
    let text = root.adaptive_json(9, false, knobs, sat.taken, "test-build");
    let back = baml.json.decode<root.engine.Transcript>(text) catch_all (e) {
        baml.json.ParseError => {
            return "parsing threw";
        },
        baml.json.DecodeError => {
            return `decoding threw on ${text}`;
        },
    };
    let dir = scratch("adaptive");
    clean_up(dir);
    let reviewed = match (root.engine.save(expected, dir)) {
        let failed: root.engine.SaveFailed => `saving failed: ${failed.message}`,
        let saved: root.engine.Saved => root.review(saved.path),
    };
    clean_up(dir);
    let concluded = reviewed.includes("every case still behaves as recorded")
        && reviewed.includes("mastered")
        && reviewed.includes("ended Budget");
    let choices = expected.exchanges
        .filter((exchange) -> {
            exchange.question.posed is root.engine.Choice
        })
        .length();
    `same=${back == expected} exchanges=${expected.exchanges.length()} choices=${choices > 0} learned=${expected.learner?.profile == sat.profile} reviewed=${concluded}`
}

test "page: the profile is exactly what the answers replay to" {
    assert.is_true(replay_matches())
}

test "page: one answer worked out at once agrees with each part on its own" {
    assert.equal(
        answered_report(),
        `marks=["right", "wrong", "withheld"] points=[4, -12, 0] profiles=true compiler=true`,
    )
}

test "page: an adaptive sitting downloads, reads back, and reviews with what it concluded" {
    assert.equal(
        adaptive_round_trip(),
        "same=true exchanges=12 choices=true learned=true reviewed=true",
    )
}

function knob_domains_report() -> string throws never {
    let declared = root.engine.Knobs.type().as_class() ?? return "Knobs is not a class";
    let boolean = bool.type();
    let numeric = declared
        .fields()
        .filter((field) -> { field.type != boolean })
        .map((field) -> { field.name });
    let stated = root.engine
        .knob_domains(root.engine.default_knobs())
        .map((domain) -> { domain.name });
    let unstated = numeric.filter((name) -> { !stated.includes(name) });
    let extra = stated.filter((name) -> { !numeric.includes(name) });
    `unstated=${unstated} extra=${extra} defaults=${root.engine.knobs_fault(root.engine.default_knobs()) ?? "legal"}`
}

test "knobs: every numeric knob has a domain, and the defaults sit inside them" {
    assert.equal(knob_domains_report(), `unstated=[] extra=[] defaults=legal`)
}

function hostile_knobs_report() -> string throws never {
    let base = root.engine.default_knobs();
    let slipping = root.engine.knobs_fault(root.engine.Knobs { ...base, slip: 2.0 }) ?? "legal";
    let endless = root.engine.knobs_fault(root.engine.Knobs {
        ...base,
        drift: float.inf(),
    }) ?? "legal";
    let empty = root.engine.knobs_fault(root.engine.Knobs { ...base, budget: 0 }) ?? "legal";
    let certain = root.engine.knobs_fault(root.engine.Knobs {
        ...base,
        target: 1.0,
    }) ?? "legal";
    `slip: ${slipping}\ndrift: ${endless}\nbudget: ${empty}\ntarget: ${certain}`
}

test "knobs: a save with a knob out of its domain is refused, and says which" {
    assert.equal(
        hostile_knobs_report(),
        "slip: slip is 2.0, and it has to be between zero and one\ndrift: drift is Infinity, and it has to be a finite number no less than zero\nbudget: budget is 0, and it has to be a whole number no less than 1\ntarget: target is 1.0, and it has to be strictly between zero and one",
    )
}

test "profile: survives JSON" {
    assert.equal(profile_round_trip(), "identical")
}

test "profile: the same session seed serves the same cases" {
    assert.is_true(sitting_is_deterministic())
}

function orders_report() -> string throws never {
    let orders = root.bank.rule_orders(4);
    let counted = [1, 2, 3, 4, 5].map((order) -> {
        orders.filter((o) -> { o.highest == order }).length()
    });
    let deepest = orders.filter((o) -> { o.highest >= 4 }).map((o) -> {
        o.rule
    });
    let never_alone = orders.filter((o) -> { o.lowest > 1 }).length();
    let servable = root.bank
        .rules()
        .filter((rule) -> { !root.bank.is_site_rule(rule.name) })
        .length();
    `rules=${orders.length()} of ${servable} by_order=${counted} deepest=${deepest} never_alone=${never_alone}`
}

test "orders: every servable rule has one, and only the carrying variance rules reach four or more" {
    assert.equal(
        orders_report(),
        `rules=33 of 33 by_order=[29, 1, 0, 1, 2] deepest=["variance/function-parameter-contravariant", "variance/function-return-covariant", "variance/function-error-covariant"] never_alone=4`,
    )
}

function served_surface(knobs: root.engine.Knobs, t: root.Taken) -> Surfaced? throws never {
    match (root.put_at(knobs, t.item, t.seed).posed) {
        let case: root.engine.Case => {
            let shape = root.bank.shapes().find((s) -> {
                `flow/${s.name}` == t.item
            }) ?? return null;
            let dealt = root.bank.deal(shape, root.algebra.all_sites(), root.engine.Seed {
                state: root.state_of(t.seed),
            }) ?? return null;
            let drawn = dealt.served();
            Surfaced {
                fact: t.item,
                compiles: root.engine.verdict_kind(case.key) == root.engine.VerdictKind.Compiles,
                features: surface_of(root.bank.cast_of(drawn, drawn.reversed), source_of(case)),
            }
        },
        root.engine.Choice => null,
    }
}

function opening(learner: Learner, session: int, window: int) -> Surfaced[] throws never {
    let knobs = root.engine.Knobs {
        ...root.engine.default_knobs(),
        practice: true,
        budget: window,
    };
    sit(learner, knobs, session).taken.filter_map((t) -> { served_surface(knobs, t) })
}

function percent_of(part: int, whole: int) -> int throws never {
    if (whole == 0) {
        return 0;
    }
    (part * 100.0 / (whole * 1.0)).iround() catch (e) {
        baml.errors.InvalidArgument => 0,
    }
}

function served_leaning_report() -> string throws never {
    let sittings: Sitting[] = [
        Sitting {
            learner: expert,
            sessions: [11, 12, 13, 14],
        },
        Sitting {
            learner: beginner,
            sessions: [21, 22, 23, 24],
        },
        Sitting {
            learner: typescripter,
            sessions: [31, 32, 33, 34],
        },
    ];
    let asked = sittings.flat_map((sitting) -> {
        sitting.sessions.flat_map((session) -> { opening(sitting.learner, session, 24) })
    });
    leaning_of(asked, 40, 15, false)
}

class Sitting {
    learner: Learner,
    sessions: int[],
}

test "sitting: nothing well enough seen in a sitting leans more than fifteen points" {
    assert.equal(served_leaning_report(), `compiles=54% of 220 leaning=[]`)
}
