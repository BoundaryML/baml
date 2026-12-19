class Grade {
    understanding: Understanding,
    feedback: string,
    missed: string[],
}

class Unjudged {
    why: string,
}

type Judged = Grade | Unjudged;

function mark_of(grade: Grade) -> string throws never {
    understanding_word(grade.understanding)
}

enum Provider {
    Anthropic,
    OpenAI,
}

class ProviderWords {
    name: string,
    key_hint: string,
}

function words_of(provider: Provider) -> ProviderWords throws never {
    match (provider) {
        Provider.Anthropic => ProviderWords {
            name: "Anthropic",
            key_hint: "sk-ant-…",
        },
        Provider.OpenAI => ProviderWords {
            name: "OpenAI",
            key_hint: "sk-…",
        },
    }
}

class Offer {
    id: string,
    label: string,
    provider: Provider,
    words: ProviderWords,
}

function offer(id: string, label: string, provider: Provider) -> Offer throws never {
    Offer {
        id,
        label,
        provider,
        words: words_of(provider),
    }
}

function offered() -> Offer[] throws never {
    [
        offer("claude-sonnet-4-5", "Claude Sonnet 4.5", Provider.Anthropic),
        offer("claude-haiku-4-5", "Claude Haiku 4.5", Provider.Anthropic),
        offer("gpt-5", "GPT-5", Provider.OpenAI),
        offer("gpt-5-mini", "GPT-5 mini", Provider.OpenAI),
    ]
}

function offer_of(id: string) -> Offer throws never {
    offered().find((offer) -> { offer.id == id })
        ?? throw baml.panics.Unreachable {
            message: `no such model: ${id}`,
        }
}

function judge_client(key: string, model: string) -> ai.Client throws never {
    let offer = offer_of(model);
    match (offer.provider) {
        Provider.Anthropic => {
            anthropic.Client.new(model = offer.id, api_key = key, headers = {
                "anthropic-dangerous-direct-browser-access": "true",
            })
        },
        Provider.OpenAI => openai.ChatClient.new(model = offer.id, api_key = key),
    }
}

function answer_sentence(said: Said?) -> string throws never {
    match (said) {
        null => "they were not sure",
        VerdictKind.Compiles => "the compiler accepts it",
        VerdictKind.Rejected => "the compiler rejects it",
        let chose: Chose => {
            if (chose.second) {
                "the compiler accepts the second program and rejects the first"
            } else {
                "the compiler accepts the first program and rejects the second"
            }
        },
    }
}

function asked_sentence(said: Said?) -> string throws never {
    match (said) {
        null => "nothing: they held back, and a reason was not asked of them",
        VerdictKind.Compiles => "why the compiler accepts it",
        VerdictKind.Rejected => "why the compiler rejects it",
        Chose => {
            "why the program they say the compiler rejects fails. They were not asked to account for the other one, and reasoning that leaves it unmentioned is not incomplete for that"
        },
    }
}

function grade(
    programs: string[],
    compiles: bool[],
    claims: string[],
    said: string,
    asked: string,
    reasoning: string,
) -> Grade {
    client: "anthropic/claude-sonnet-4-5"
    prompt: `
        You are marking a learner's reasoning about the BAML type system.

        They were shown ${programs.length()} program(s) and asked what the
        compiler makes of them. The compiler's answer is known and is not in
        question; you are marking whether their REASONING reaches it by the
        rules the case actually turns on.

        Mark it Sound if it applies the rules of the rubric correctly to reach
        the answer; Partial if it reaches the right answer with a gap or an
        error the rules would have caught; Wrong if it rests on a rule the
        type system does not have, or contradicts one it does. A right answer
        for a wrong reason is Wrong. Quote in the missed list every rubric
        line their reasoning did not reach. In the feedback, tell them in a
        short paragraph what they had right and what the rubric says that
        they did not: speak to the learner, cite the rules, and do not restate
        the program.

        ${ctx.output_format()}

        ${role("user")}
        ${for (let i = 0; i < programs.length(); i = i + 1)}Program ${i + 1}, which the compiler ${if (compiles[i])}ACCEPTS${else}REJECTS${endif}:
        <program>
        ${programs[i]}
        </program>

        ${endfor}The rules this case turns on, instantiated at its types. This is the
        rubric: reasoning is sound when it reaches the answer by these, and
        wrong when it reaches it by something else or not at all.
        ${for (let claim in claims)}- ${claim}
        ${endfor}
        The learner answered that ${said}. They were then asked for one
        thing only: ${asked}. Mark what they were asked for.

        Their reasoning:
        """
        ${reasoning}
        """
    `
}

function judge_reasoning(
    key: string,
    model: string,
    revealed: Revealed,
    said: string,
    reasoning: string,
) -> Judged throws never {
    let answer = said_of(said);
    let programs = revealed.programs.map((program) -> { source_of(program.files) });
    let compiles = revealed.programs.map((program) -> { program.compiles });
    let claims = rubric(revealed, answer).map((claim) -> { claim.instance });
    grade@spec(
        programs,
        compiles,
        claims,
        answer_sentence(answer),
        asked_sentence(answer),
        reasoning,
    )
    .call(client = judge_client(key, model)) catch (e) {
        ai.errors.Failure => Unjudged { why: `${e}` },
        baml.errors.InvalidArgument => Unjudged { why: `${e}` },
        baml.errors.Timeout => Unjudged { why: `${e}` },
        baml.errors.UnknownError => Unjudged { why: `${e}` },
        reflect.errors.CompilationError => Unjudged { why: `${e}` },
    }
}
