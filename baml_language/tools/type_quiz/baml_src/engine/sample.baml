class Hinge {
    allowance: float,
    hard_cap: float?,
}

class Weight {
    weight: float,
    hinge: Hinge?,
}

class Weights {
    entries: map<string, Weight>,
}

function shape(hinge: Hinge?, value: float) -> float? throws never {
    let h = hinge ?? return value;
    if let cap: float = h.hard_cap {
        if (value > cap) {
            return null;
        }
    }
    let excess = value - h.allowance;
    if (excess > 0.0) {
        excess * excess
    } else {
        0.0
    }
}

function score(features: map<string, float>, weights: Weights) -> float? throws never {
    let start: float? = 0.0;
    weights.entries.keys().collect().reduce(
        (total, name) -> {
            let acc = total ?? return null;
            let entry = weights.entries[name];
            let shaped = shape(entry.hinge, features.get(name) ?? 0.0) ?? return null;
            acc + entry.weight * shaped
        },
        start,
    )
}

class Scored {
    item: string,
    seed: Seed,
    candidate: Candidate,
    score: float,
}

function streams(seed: Seed, count: int) -> Seed[] throws never {
    let none: Seed[] = [];
    baml.iter.Range.new(0, count).reduce(
        (acc, i) -> {
            let pair = split(acc.next);
            Rolled<Seed[]> {
                value: acc.value.concat([pair.right]),
                next: pair.left,
            }
        },
        Rolled<Seed[]> {
            value: none,
            next: seed,
        },
    ).value
}

function generate(item: Item, seed: Seed) -> Candidate? throws never {
    item.generate(seed)
}

function draw(item: Item, seed: Seed, weights: Weights, count: int) -> Scored[] throws never {
    let id = item.id();
    streams(seed, count).filter_map((s) -> {
        let candidate = generate(item, s) ?? return null;
        let value = score_of(candidate, weights) ?? return null;
        Scored {
            item: id,
            seed: s,
            candidate,
            score: value,
        }
    })
}

function score_of(candidate: Candidate, weights: Weights) -> float? throws never {
    let castings = candidate.castings;
    if (castings.length() == 0) {
        throw baml.panics.Unreachable {
            message: "a candidate with no way to be served",
        };
    }
    let scores = castings.filter_map((casting) -> { score(casting.features, weights) });
    if (scores.length() != castings.length()) {
        return null;
    }
    mean(scores)
}

function mean(values: float[]) -> float throws never {
    values.reduce((acc, value) -> { acc + value }, 0.0) / (values.length() * 1.0)
}

class Walk {
    cumulative: float,
    chosen: Scored?,
}

function pick(scored: Scored[], seed: Seed) -> Scored? throws never {
    let first = scored.at(0) ?? return null;
    let top = scored.reduce((acc, s) -> { acc.max(s.score) }, first.score);
    let total = scored.reduce((acc, s) -> { acc + baml.Float.exp(s.score - top) }, 0.0);
    let u = unit(seed) * total;
    let walk = scored.reduce(
        (acc, s) -> {
            match (acc.chosen) {
                Scored => acc,
                null => {
                    let cumulative = acc.cumulative + baml.Float.exp(s.score - top);
                    Walk {
                        cumulative,
                        chosen: if (u < cumulative) { s } else { null },
                    }
                },
            }
        },
        Walk {
            cumulative: 0.0,
            chosen: null,
        },
    );
    walk.chosen ?? scored.at(-1)
}

function unit(seed: Seed) -> float throws never {
    below(seed, 1073741824).value * 1.0 / 1073741824.0
}

function schedule(seed: Seed, length: int) -> Rolled<VerdictKind[]> throws never {
    let none: VerdictKind[] = [];
    baml.iter.Range.new(0, length).reduce(
        (acc, i) -> {
            let drawn = below(acc.next, 2);
            let kind = if (drawn.value == 0) {
                VerdictKind.Compiles
            } else {
                VerdictKind.Rejected
            };
            Rolled<VerdictKind[]> {
                value: acc.value.concat([kind]),
                next: drawn.next,
            }
        },
        Rolled<VerdictKind[]> {
            value: none,
            next: seed,
        },
    )
}

class Served {
    wanted: VerdictKind,
    chosen: Scored,
}

class Starved {
    wanted: VerdictKind,
}

type Turn = Served | Starved;

function fell_back(turn: Served) -> bool throws never {
    verdict_kind(turn.chosen.candidate.case.key) != turn.wanted
}

function served(turns: Turn[]) -> Served[] throws never {
    turns.filter_map((turn) -> {
        match (turn) {
            let s: Served => s,
            Starved => null,
        }
    })
}

class Budget {
    per_step: int,
    draws: int,
    redraws: int,
}

class Planned {
    wanted: VerdictKind,
    seed: Seed,
}

function session(items: Item[], seed: Seed, weights: Weights, length: int, budget: Budget) -> Turn[]
    throws never
{
    let verified = items.filter((item) -> { item.status() is Verified });
    let plan = schedule(seed, length);
    let step_seeds = streams(plan.next, length);
    let planned: Planned[] = baml.iter.Range.new(0, length)
        .map((i) -> {
            Planned {
                wanted: plan.value[i],
                seed: step_seeds[i],
            }
        })
        .collect();
    planned.map((p) -> { turn(verified, p, weights, budget) })
}

class Drawn {
    pool: Scored[],
    wanted: Scored[],
}

function turn(items: Item[], planned: Planned, weights: Weights, budget: Budget) -> Turn
    throws never
{
    let seeds = split(planned.seed);
    let none: Scored[] = [];
    let drawn = streams(seeds.left, budget.redraws + 1).reduce(
        (acc, batch_seed) -> {
            if (acc.wanted.length() > 0) {
                return acc;
            }
            let pool = acc.pool.concat(batch(items, batch_seed, weights, budget));
            Drawn {
                pool,
                wanted: pool.filter((c) -> {
                    verdict_kind(c.candidate.case.key) == planned.wanted
                }),
            }
        },
        Drawn {
            pool: none,
            wanted: none,
        },
    );
    let candidates = if (drawn.wanted.length() > 0) {
        drawn.wanted
    } else {
        drawn.pool
    };
    match (pick(candidates, seeds.right)) {
        let chosen: Scored => Served {
            wanted: planned.wanted,
            chosen,
        },
        null => Starved {
            wanted: planned.wanted,
        },
    }
}

function foil_of(item: Item, seed: Seed) -> Foil? throws never {
    item.foil(seed)
}

function batch(items: Item[], seed: Seed, weights: Weights, budget: Budget) -> Scored[]
    throws never
{
    let count = items.length();
    if (count == 0) {
        return [];
    }
    streams(seed, budget.per_step).flat_map((s) -> {
        let choice = below(s, count);
        draw(items[choice.value], choice.next, weights, budget.draws)
    })
}
