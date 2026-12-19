function question_of(turn: Served) -> Question throws never {
    Question {
        item: turn.chosen.item,
        seed: turn.chosen.seed.state,
        posed: turn.chosen.candidate.case,
    }
}

function plan(
    items: Item[],
    seed: Seed,
    weights: Weights,
    length: int,
    budget: Budget,
) -> Question[] throws never {
    served(session(items, seed, weights, length, budget)).map((turn) -> { question_of(turn) })
}

function question_at(
    items: Item[],
    seed: Seed,
    weights: Weights,
    length: int,
    budget: Budget,
    index: int,
) -> Question? throws never {
    plan(items, seed, weights, length, budget).at(index)
}

class Reported {
    compiles: bool,
    codes: string[],
    messages: string[],
}

function report(case: Case) -> Reported throws never {
    match (compile(case.files)) {
        let failed: CompileFailed => {
            Reported {
                compiles: false,
                codes: codes_of(failed.diagnostics),
                messages: messages_of(failed.diagnostics),
            }
        },
        let threw: InitThrew => Reported {
            compiles: true,
            codes: [],
            messages: [threw.message],
        },
        reflect.Package => Reported {
            compiles: true,
            codes: [],
            messages: [],
        },
    }
}

class Put {
    posed: Posed,
    traps: string[],
}

function pose_seed(state: int) -> Seed throws never {
    seed_for("pose", state)
}

function choosing(knobs: Knobs, seed: Seed) -> bool throws never {
    unit(split(seed).left) < knobs.contrast
}

function put(candidate: Candidate, foil: () -> Foil? throws never, knobs: Knobs, seed: Seed) -> Put
    throws never
{
    let alone = Put {
        posed: candidate.case,
        traps: candidate.served.traps,
    };
    if (!choosing(knobs, seed)) {
        return alone;
    }
    let found = foil() ?? return alone;
    let order = below(split(seed).right, 2);
    let choice = contrast(candidate.case, found, order.value == 0) ?? return alone;
    Put {
        posed: choice,
        traps: choice.traps,
    }
}

function put_drawn(knobs: Knobs, item: Item, seed: Seed, candidate: Candidate) -> Put throws never {
    put(
        candidate,
        () -> { foil_of(item, seed) },
        knobs,
        pose_seed(seed.state),
    )
}

function contrast(case: Case, foil: Foil, compiles_first: bool) -> Choice? throws never {
    let against = foil.case;
    match (verdict_kind(case.key)) {
        VerdictKind.Compiles => {
            if (verdict_kind(against.key) == VerdictKind.Rejected) {
                Choice {
                    compiles: case,
                    rejected: against,
                    difference: foil.difference,
                    traps: foil.traps,
                    compiles_first,
                }
            } else {
                null
            }
        },
        VerdictKind.Rejected => {
            if (verdict_kind(against.key) == VerdictKind.Compiles) {
                Choice {
                    compiles: against,
                    rejected: case,
                    difference: foil.difference,
                    traps: foil.traps,
                    compiles_first,
                }
            } else {
                null
            }
        },
    }
}

class Verdicted {
    files: map<string, string>,
    compiles: bool,
    reported: Reported,
    claims: Claim[],
}

class Revealed {
    programs: Verdicted[],
    shared: Claim[],
    difference: string,
}

function source_of(files: map<string, string>) -> string throws never {
    files.values().collect().join("\n")
}

function rubric(revealed: Revealed, said: Said?) -> Claim[] throws never {
    let at = match (said) {
        null => {
            return [];
        },
        VerdictKind => 0,
        let chose: Chose => {
            if (chose.second) {
                0
            } else {
                1
            }
        },
    };
    revealed.shared.concat(revealed.programs.at(at)?.claims ?? [])
}

function reveal(posed: Posed) -> Revealed throws never {
    let cases = cases_of(posed);
    let shared = shared_claims(cases.map((case) -> { case.trace }));
    Revealed {
        programs: cases.map((case) -> {
            Verdicted {
                files: case.files,
                compiles: verdict_kind(case.key) == VerdictKind.Compiles,
                reported: report(case),
                claims: case.trace.slice(shared.length(), case.trace.length()),
            }
        }),
        shared,
        difference: match (posed) {
            Case => "",
            let choice: Choice => choice.difference,
        },
    }
}
