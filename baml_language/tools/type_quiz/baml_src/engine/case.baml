class Section {
    heading: string,
}

class Gap {
    id: string,
}

type SpecRef = Section | Gap;

class Rule {
    name: string,
    spec: SpecRef,
    quote: string,
    more: string[],

    function quotes(self) -> string[] throws never {
        [self.quote].concat(self.more)
    }

    function statement(self) -> string throws never {
        self.quotes().join(" … ")
    }
}

class Claim {
    rule: Rule,
    instance: string,
    bearing: bool,
}

class Compiles {
    tests: string[],
}

class Rejected {
    code: string,
    more: string[],
    at: Region,

    function codes(self) -> string[] throws never {
        [self.code].concat(self.more)
    }
}

class Region {
    file: string,
    start: int,
    end: int,
}

type Verdict = Compiles | Rejected;

enum VerdictKind {
    Compiles,
    Rejected,
}

function verdict_kind(verdict: Verdict) -> VerdictKind throws never {
    match (verdict) {
        Compiles => VerdictKind.Compiles,
        Rejected => VerdictKind.Rejected,
    }
}

class Case {
    files: map<string, string>,
    key: Verdict,
    trace: Claim[],
}

function one_file(name: string, source: string) -> map<string, string> throws never {
    let files: map<string, string> = {};
    files.set(name, source);
    files
}

class Casting {
    rules: string[],
    traps: string[],
    features: map<string, float>,
}

class Candidate {
    case: Case,
    served: Casting,
    castings: Casting[],

    function new(case: Case, served: Casting, castings: Casting[]) -> Candidate throws never {
        let among = castings.some((casting) -> { casting == served });
        if (!among) {
            throw baml.panics.Unreachable {
                message: "a candidate served as something its draw could not be",
            };
        }
        Candidate {
            case,
            served,
            castings,
        }
    }
}

class Foil {
    case: Case,
    difference: string,
    traps: string[],
}

class Choice {
    compiles: Case,
    rejected: Case,
    difference: string,
    traps: string[],
    compiles_first: bool,

    function first(self) -> Case throws never {
        if (self.compiles_first) {
            self.compiles
        } else {
            self.rejected
        }
    }

    function second(self) -> Case throws never {
        if (self.compiles_first) {
            self.rejected
        } else {
            self.compiles
        }
    }

    function shown(self) -> Case[] throws never {
        [self.first(), self.second()]
    }

    function second_compiles(self) -> bool throws never {
        !self.compiles_first
    }
}

type Posed = Case | Choice;

function cases_of(posed: Posed) -> Case[] throws never {
    match (posed) {
        let case: Case => [case],
        let choice: Choice => choice.shown(),
    }
}

function rules_of(posed: Posed) -> string[] throws never {
    bearing_rules(shared_claims(cases_of(posed).map((case) -> { case.trace })))
}

function bearing_rules(trace: Claim[]) -> string[] throws never {
    trace.filter((claim) -> { claim.bearing }).map((claim) -> {
        claim.rule.name
    })
}

function shared_claims(traces: Claim[][]) -> Claim[] throws never {
    let first = traces.at(0) ?? return [];
    let differs = baml.iter.Range.new(0, first.length()).find((i) -> {
        !traces.every((trace) -> { trace.length() > i && trace[i] == first[i] })
    });
    first.slice(0, differs ?? first.length())
}

class Verified {}

enum Contradiction {
    Accepts,
    Rejects,
    Misreports,
}

class CompilerDiverges {
    divergence: string,
    contradiction: Contradiction,
}

class SpecOnly {
    gap: string,
}

type Status = Verified | CompilerDiverges | SpecOnly;

interface Item {
    function id(self) -> string throws never;

    function status(self) -> Status throws never;

    function generate(self, seed: Seed) -> Candidate? throws never;

    function foil(self, seed: Seed) -> Foil? throws never;
}
