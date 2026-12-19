function fixture_revealed() -> root.engine.Revealed throws never {
    root.engine.Revealed {
        programs: [
            root.engine.Verdicted {
                files: root.engine.one_file(
                    "main.baml",
                    "function settle(value: 1) -> void {\n    let target: int = value;\n}\n",
                ),
                compiles: true,
                reported: root.engine.Reported {
                    compiles: true,
                    codes: [],
                    messages: [],
                },
                claims: [],
            },
        ],
        shared: fixture_claims(),
        difference: "",
    }
}

function fixture_claims() -> root.engine.Claim[] throws never {
    [
        root.engine.Claim {
            rule: root.bank.literal_subtype_of_concrete(),
            instance: "`1` is a strict subtype of `int`",
            bearing: true,
        },
        root.engine.Claim {
            rule: root.bank.flow_requires_subtype(),
            instance: "at the initializer of an annotated binding, a value of type `1` meets a slot of type `int`: `1` <: `int` holds, so the program compiles",
            bearing: true,
        },
    ]
}

class Live {
    key: string,
    model: string,
}

function env_key(name: string) -> string throws never {
    baml.env.get(name) catch_all (e) {
        baml.errors.Io => "",
        baml.errors.ParseError => "",
    } ?? ""
}

function live_for(name: string, provider: root.engine.Provider) -> Live? throws never {
    let key = env_key(name);
    if (key == "") {
        return null;
    }
    let offer = root.engine.offered().find((offer) -> {
        offer.provider == provider
    }) ?? return null;
    Live {
        key,
        model: offer.id,
    }
}

function live_judge() -> Live throws never {
    live_for("ANTHROPIC_API_KEY", root.engine.Provider.Anthropic)
        ?? live_for("OPENAI_API_KEY", root.engine.Provider.OpenAI)
        ?? Live { key: "", model: "" }
}

function marked(reasoning: string) -> root.engine.Grade {
    let judge = live_judge();
    let judged = root.engine.judge_reasoning(
        judge.key,
        judge.model,
        fixture_revealed(),
        "compiles",
        reasoning,
    );
    match (judged) {
        let grade: root.engine.Grade => grade,
        let unjudged: root.engine.Unjudged => {
            throw baml.panics.Unreachable {
                message: `the judge refused: ${unjudged.why}`,
            };
        },
    }
}

testset "live" with testing.Sequential() {
    test "preconditions" {
        assert.is_true(true)
    }
    if (live_judge().key != "") {
        test "sound reasoning is marked sound" {
            let grade = marked(
                "A literal type like `1` is a subtype of its concrete type `int`, and a `let` with an annotation accepts any subtype of the annotation, so this compiles.",
            );
            assert.is_true(grade.understanding == root.engine.Understanding.Sound)
        }
        test "a right answer for a wrong reason is not marked sound" {
            let grade = marked(
                "It compiles because `int` and `1` are the same type; the number is just how you write an int.",
            );
            assert.is_true(grade.understanding != root.engine.Understanding.Sound)
        }
    } else {
        log.warn(
            "live::grader not registered: neither ANTHROPIC_API_KEY nor OPENAI_API_KEY is set",
        )
    }
}
