enum Mode {
    Simple,
    Full,
}

function mode_name(mode: Mode) -> string throws never {
    match (mode) {
        Mode.Simple => "simple",
        Mode.Full => "full",
    }
}

class Prompt {
    item: string,
    seed: bigint,
    program: map<string, string>,
    against: map<string, string>?,
}

class Question {
    item: string,
    seed: int,
    posed: Posed,
}

function prompt_of(question: Question) -> Prompt throws never {
    let item = question.item;
    let seed = question.seed * 1n;
    match (question.posed) {
        let case: Case => Prompt {
            item,
            seed,
            program: case.files,
            against: null,
        },
        let choice: Choice => {
            Prompt {
                item,
                seed,
                program: choice.first().files,
                against: choice.second().files,
            }
        },
    }
}

class Chose {
    second: bool,
}

type Said = VerdictKind | Chose;

function said_of(word: string) -> Said? throws never {
    if (word == "compiles") {
        VerdictKind.Compiles
    } else if (word == "rejected") {
        VerdictKind.Rejected
    } else if (word == "first") {
        Chose { second: false }
    } else if (word == "second") {
        Chose { second: true }
    } else if (word == "unsure") {
        null
    } else {
        throw baml.panics.Unreachable {
            message: `no such answer: ${word}`,
        };
    }
}

class Answer {
    said: Said?,
    reasoning: string,
}

enum Understanding {
    Sound,
    Partial,
    Wrong,
}

class Reasoning {
    understanding: Understanding,
    marked_by: string?,
}

class Judgement {
    verdict_correct: bool?,
    reasoning: Reasoning?,
}

class Exchange {
    question: Question,
    answer: Answer,
    judgement: Judgement,
}

class Learned {
    knobs: Knobs,
    profile: Profile,
}

class Transcript {
    mode: Mode,
    seed: int,
    exchanges: Exchange[],
    learner: Learned?,
    built: string?,
}

function understanding_word(understanding: Understanding) -> string throws never {
    match (understanding) {
        Understanding.Sound => "sound",
        Understanding.Partial => "partial",
        Understanding.Wrong => "wrong",
    }
}

function judge(question: Question, answer: Answer, reasoning: Reasoning?) -> Judgement
    throws never
{
    let verdict_correct = match (answer.said) {
        let verdict: VerdictKind => matches_verdict(question.posed, verdict),
        let chose: Chose => matches_choice(question.posed, chose),
        null => null,
    };
    Judgement {
        verdict_correct,
        reasoning,
    }
}

function matches_verdict(posed: Posed, verdict: VerdictKind) -> bool throws never {
    match (posed) {
        let case: Case => verdict == verdict_kind(case.key),
        Choice => {
            throw baml.panics.Unreachable {
                message: "a verdict was given for a question that showed two programs",
            };
        },
    }
}

function matches_choice(posed: Posed, chose: Chose) -> bool throws never {
    match (posed) {
        Case => {
            throw baml.panics.Unreachable {
                message: "a choice was given for a question that showed one program",
            };
        },
        let choice: Choice => chose.second == choice.second_compiles(),
    }
}

class Score {
    asked: int,
    committed: int,
    answers_right: int,
    sound: int,
    partial: int,
    wrong: int,
    unmarked: int,
}

function marked(transcript: Transcript) -> Understanding[] throws never {
    transcript.exchanges.filter_map((exchange) -> {
        exchange.judgement.reasoning?.understanding
    })
}

function how_many(understandings: Understanding[], of: Understanding) -> int throws never {
    understandings.filter((u) -> { u == of }).length()
}

function tally(transcript: Transcript) -> Score throws never {
    let understandings = marked(transcript);
    Score {
        asked: transcript.exchanges.length(),
        committed: transcript.exchanges
            .filter((exchange) -> { exchange.judgement.verdict_correct != null })
            .length(),
        answers_right: transcript.exchanges
            .filter((exchange) -> { exchange.judgement.verdict_correct == true })
            .length(),
        sound: how_many(understandings, Understanding.Sound),
        partial: how_many(understandings, Understanding.Partial),
        wrong: how_many(understandings, Understanding.Wrong),
        unmarked: transcript.exchanges.length() - understandings.length(),
    }
}

class Saved {
    path: string,
}

class SaveFailed {
    path: string,
    message: string,
}

type SaveResult = Saved | SaveFailed;

class Loaded {
    transcript: Transcript,
}

class LoadFailed {
    path: string,
    message: string,
}

type LoadResult = Loaded | LoadFailed;

function exists(path: string) -> bool throws never {
    baml.fs.exists(path) catch (e) {
        baml.errors.Io => false,
    }
}

function transcript_path(dir: string, mode: Mode, seed: int) -> string throws never {
    let stem = `${dir}/${mode_name(mode)}-${seed}`;
    baml.iter.Range.new(0, 1000)
        .map((n) -> { `${stem}-${n}.json` })
        .find((path) -> { !exists(path) })
        ?? `${stem}-full.json`
}

function save(transcript: Transcript, dir: string) -> SaveResult throws never {
    let path = transcript_path(dir, transcript.mode, transcript.seed);
    let written: string | SaveFailed = baml.json.stringify(transcript) catch_all (e) {
        _ => SaveFailed {
            path,
            message: `${e}`,
        },
    };
    match (written) {
        let failed: SaveFailed => failed,
        let text: string => {
            let bytes: int | SaveFailed = baml.fs.write(path, `${text}\n`) catch_all (e) {
                _ => SaveFailed {
                    path,
                    message: `${e}`,
                },
            };
            match (bytes) {
                let failed: SaveFailed => failed,
                int => Saved { path },
            }
        },
    }
}

function decode(path: string, text: string) -> Transcript | LoadFailed throws never {
    baml.json.decode<Transcript>(text) catch_all (e) {
        _ => LoadFailed {
            path,
            message: `${e}`,
        },
    }
}

function load(path: string) -> LoadResult throws never {
    let read: string | LoadFailed = baml.fs.read(path) catch_all (e) {
        _ => LoadFailed {
            path,
            message: `${e}`,
        },
    };
    match (read) {
        let failed: LoadFailed => failed,
        let text: string => {
            let parsed: Transcript | LoadFailed = decode(path, text);
            match (parsed) {
                let failed: LoadFailed => failed,
                let transcript: Transcript => Loaded { transcript },
            }
        },
    }
}
