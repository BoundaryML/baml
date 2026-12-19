class RuleOrder {
    rule: string,
    lowest: int,
    highest: int,
}

class Skill {
    rule: string,
    lowest: int,
    order: int,
    offset: float,
    variance: float,
    marked: float?,
    highest_right: int,
    wrong_streak: int,
    seen: int,
    last_step: int,
}

class Suspicion {
    model: string,
    score: float,
    variance: float,
}

function suspicion_z(suspicion: Suspicion) -> float throws never {
    if (suspicion.variance <= 0.0) {
        0.0
    } else {
        suspicion.score / baml.Float.sqrt(suspicion.variance)
    }
}

class Profile {
    ability: float,
    variance: float,
    step: int,
    committed: int,
    right: int,
    held_back: int,
    unknown_mass: float,
    skills: Skill[],
    suspicions: Suspicion[],
    served: map<string, int>,
    quiet: int,
}

class Knobs {
    bar: float,
    target: float,
    confidence: float,
    strict: bool,
    band: float,
    budget: int,
    stall_after: int,
    minimum: int,
    aim: float,
    inform: float,
    exposure: float,
    rest: int,
    recheck: int,
    contrast: float,
    practice: bool,
    slip: float,
    trap_slip: float,
    drift: float,
    suspect: float,
    clear: float,
}

function default_knobs() -> Knobs throws never {
    Knobs {
        bar: 0.75,
        target: 0.75,
        confidence: 0.1,
        strict: false,
        band: 1.5,
        budget: 140,
        stall_after: 20,
        minimum: 40,
        aim: 0.8,
        inform: 1.0,
        exposure: 1.5,
        rest: 3,
        recheck: 15,
        contrast: 0.5,
        practice: false,
        slip: 0.08,
        trap_slip: 0.15,
        drift: 0.002,
        suspect: 3.0,
        clear: 1.0,
    }
}

function prior_variance() -> float throws never {
    2.25
}

function prior_rule_variance() -> float throws never {
    0.25
}

function fresh(rules: RuleOrder[], models: string[]) -> Profile throws never {
    Profile {
        ability: 0.0,
        variance: prior_variance(),
        step: 0,
        committed: 0,
        right: 0,
        held_back: 0,
        unknown_mass: 0.0,
        skills: rules.map((r) -> {
            Skill {
                rule: r.rule,
                lowest: r.lowest,
                order: r.highest,
                offset: 0.0,
                variance: prior_rule_variance(),
                marked: null,
                highest_right: 0,
                wrong_streak: 0,
                seen: 0,
                last_step: 0,
            }
        }),
        suspicions: models.map((model) -> {
            Suspicion {
                model,
                score: 0.0,
                variance: 0.0,
            }
        }),
        served: {},
        quiet: 0,
    }
}

function logistic(x: float) -> float throws never {
    1.0 / (1.0 + baml.Float.exp(0.0 - x))
}

function ratio(numerator: float, denominator: float) -> float throws never {
    numerator / denominator.max(0.000001)
}

function skill_of(profile: Profile, rule: string) -> Skill? throws never {
    profile.skills.find((skill) -> { skill.rule == rule })
}

function strength(profile: Profile, rule: string) -> float throws never {
    profile.ability + (skill_of(profile, rule)?.offset ?? 0.0)
}

function knowing(profile: Profile, knobs: Knobs, rules: string[], traps: int) -> float
    throws never
{
    let held = rules.reduce(
        (acc, rule) -> { acc * logistic(strength(profile, rule)) },
        1.0,
    );
    held * baml.Float.pow(1.0 - knobs.trap_slip, traps * 1.0)
}

function commits(profile: Profile, knobs: Knobs) -> float throws never {
    let prior = 4.0;
    let holds = ratio(
        profile.held_back * 1.0 + prior * knobs.bar,
        profile.unknown_mass + prior,
    );
    (1.0 - holds).max(0.02).min(0.98)
}

class Chances {
    right: float,
    wrong: float,
    withheld: float,
}

function chances(q: float, knobs: Knobs, commits: float) -> Chances throws never {
    Chances {
        right: q * (1.0 - knobs.slip) + (1.0 - q) * commits / 2.0,
        wrong: q * knobs.slip + (1.0 - q) * commits / 2.0,
        withheld: (1.0 - q) * (1.0 - commits),
    }
}

function slopes(knobs: Knobs, commits: float) -> Chances throws never {
    Chances {
        right: 1.0 - knobs.slip - commits / 2.0,
        wrong: knobs.slip - commits / 2.0,
        withheld: 0.0 - (1.0 - commits),
    }
}

function taken(of: Chances, verdict: bool?) -> float throws never {
    match (verdict) {
        let right: bool => {
            if (right) {
                of.right
            } else {
                of.wrong
            }
        },
        null => of.withheld,
    }
}

function information(profile: Profile, knobs: Knobs, rules: string[], traps: int) -> float
    throws never
{
    let q = knowing(profile, knobs, rules, traps);
    let commit_rate = commits(profile, knobs);
    let chance = chances(q, knobs, commit_rate);
    let slope = slopes(knobs, commit_rate);
    let about_q = ratio(slope.right * slope.right, chance.right)
        + ratio(slope.wrong * slope.wrong, chance.wrong)
        + ratio(slope.withheld * slope.withheld, chance.withheld);
    let doubts = rules.map((rule) -> { 1.0 - logistic(strength(profile, rule)) });
    let total_doubt = doubts.reduce((acc, doubt) -> { acc + doubt }, 0.0);
    let by_ability = q * total_doubt * q * total_doubt;
    let by_rules = profile.skills.reduce(
        (acc, skill) -> {
            let gradient =
                q * times_in(rules, skill.rule) * (1.0 - logistic(strength(profile, skill.rule)));
            acc + gradient * gradient
        },
        0.0,
    );
    about_q * (by_ability + by_rules)
}

function predict(profile: Profile, knobs: Knobs, rules: string[], traps: int) -> float
    throws never
{
    chances(
        knowing(profile, knobs, rules, traps),
        knobs,
        commits(profile, knobs),
    ).right
}

function z_for(tail: float) -> float throws never {
    if (tail <= 0.0 || tail >= 1.0) {
        throw baml.panics.Unreachable {
            message: `no bound leaves ${tail} of a normal above it`,
        };
    }
    0.0 - inverse_normal(tail)
}

function inverse_normal(p: float) -> float throws never {
    let low = 0.02425;
    if (p < low) {
        return lower_tail(p);
    }
    if (p > 1.0 - low) {
        return 0.0 - lower_tail(1.0 - p);
    }
    let q = p - 0.5;
    let r = q * q;
    let numerator = (
        (
            (((0.0 - 39.69683028665376) * r + 220.9460984245205) * r - 275.9285104469687) * r
                + 138.357751867269
        ) * r
            - 30.66479806614716
    ) * r
        + 2.506628277459239;
    let denominator = (
        (
            (((0.0 - 54.47609879822406) * r + 161.5858368580409) * r - 155.6989798598866) * r
                + 66.80131188771972
        ) * r
            - 13.28068155288572
    ) * r
        + 1.0;
    numerator * q / denominator
}

function lower_tail(p: float) -> float throws never {
    let q = baml.Float.sqrt(0.0 - 2.0 * baml.Float.ln(p));
    let numerator = (
        (
            (((0.0 - 0.007784894002430293) * q - 0.3223964580411365) * q - 2.400758277161838) * q
                - 2.549732539343734
        ) * q
            + 4.374664141464968
    ) * q
        + 2.938163982698783;
    let denominator = (
        ((0.007784695709041462 * q + 0.3224671290700398) * q + 2.445134137142996) * q
            + 3.754408661907416
    ) * q
        + 1.0;
    numerator / denominator
}

function rule_z(profile: Profile, knobs: Knobs) -> float throws never {
    let rules = profile.skills.length().max(1) * 1.0;
    z_for(knobs.confidence / rules)
}

class KnobDomain {
    name: string,
    value: string,
    holds: bool,
    domain: string,
}

function open_unit(name: string, value: float) -> KnobDomain throws never {
    KnobDomain {
        name,
        value: `${value}`,
        holds: value.is_finite() && value > 0.0 && value < 1.0,
        domain: "strictly between zero and one",
    }
}

function closed_unit(name: string, value: float) -> KnobDomain throws never {
    KnobDomain {
        name,
        value: `${value}`,
        holds: value.is_finite() && value >= 0.0 && value <= 1.0,
        domain: "between zero and one",
    }
}

function positive(name: string, value: float) -> KnobDomain throws never {
    KnobDomain {
        name,
        value: `${value}`,
        holds: value.is_finite() && value > 0.0,
        domain: "a finite number above zero",
    }
}

function non_negative(name: string, value: float) -> KnobDomain throws never {
    KnobDomain {
        name,
        value: `${value}`,
        holds: value.is_finite() && value >= 0.0,
        domain: "a finite number no less than zero",
    }
}

function counting_from(name: string, value: int, low: int) -> KnobDomain throws never {
    KnobDomain {
        name,
        value: `${value}`,
        holds: value >= low,
        domain: `a whole number no less than ${low}`,
    }
}

function knob_domains(knobs: Knobs) -> KnobDomain[] throws never {
    [
        open_unit("bar", knobs.bar),
        open_unit("confidence", knobs.confidence),
        open_unit("target", knobs.target),
        closed_unit("aim", knobs.aim),
        closed_unit("contrast", knobs.contrast),
        closed_unit("slip", knobs.slip),
        closed_unit("trap_slip", knobs.trap_slip),
        positive("band", knobs.band),
        non_negative("inform", knobs.inform),
        non_negative("exposure", knobs.exposure),
        non_negative("drift", knobs.drift),
        non_negative("suspect", knobs.suspect),
        non_negative("clear", knobs.clear),
        counting_from("budget", knobs.budget, 1),
        counting_from("stall_after", knobs.stall_after, 1),
        counting_from("minimum", knobs.minimum, 0),
        counting_from("rest", knobs.rest, 0),
        counting_from("recheck", knobs.recheck, 1),
    ]
}

function knobs_fault(knobs: Knobs) -> string? throws never {
    let broken = knob_domains(knobs).find((domain) -> { !domain.holds }) ?? return null;
    `${broken.name} is ${broken.value}, and it has to be ${broken.domain}`
}

function floor_of(profile: Profile, knobs: Knobs, skill: Skill) -> float throws never {
    (
        profile.ability
            + skill.offset
            - rule_z(profile, knobs) * baml.Float.sqrt(profile.variance + skill.variance)
    )
}

function climbed_rung(profile: Profile, knobs: Knobs, skill: Skill) -> int throws never {
    let held = logistic(profile.ability + skill.offset);
    baml.iter.Range.new(1, skill.highest_right + 1).reduce(
        (acc, order) -> {
            if (baml.Float.pow(held, order * 1.0) >= knobs.target) {
                order
            } else {
                acc
            }
        },
        0,
    )
}

function mastered(profile: Profile, knobs: Knobs, skill: Skill) -> bool throws never {
    logistic(floor_of(profile, knobs, skill)) >= knobs.target && skill.highest_right >= skill.order
}

function mastered_rules(profile: Profile, knobs: Knobs) -> string[] throws never {
    profile.skills.filter_map((skill) -> {
        if (mastered(profile, knobs, skill)) {
            skill.rule
        } else {
            null
        }
    })
}

class Observed {
    item: string,
    rules: string[],
    traps: string[],
    verdict: bool?,
}

class Posterior {
    mean: float,
    variance: float,
}

function updated(
    mean: float,
    variance: float,
    gradient: float,
    score: float,
    information: float,
) -> Posterior throws never {
    let sensitivity = gradient * gradient;
    let after = 1.0 / (1.0 / variance + information * sensitivity);
    Posterior {
        mean: (mean + after * score * gradient).max(0.0 - 8.0).min(8.0),
        variance: after,
    }
}

function times_in(rules: string[], rule: string) -> float throws never {
    rules.filter((held) -> { held == rule }).length() * 1.0
}

function observe(profile: Profile, knobs: Knobs, seen: Observed) -> Profile throws never {
    let commit_rate = commits(profile, knobs);
    let q = knowing(profile, knobs, seen.rules, seen.traps.length());
    let chance = chances(q, knobs, commit_rate);
    let slope = slopes(knobs, commit_rate);
    let score = ratio(taken(slope, seen.verdict), taken(chance, seen.verdict));
    let information = ratio(slope.right * slope.right, chance.right)
        + ratio(slope.wrong * slope.wrong, chance.wrong)
        + ratio(slope.withheld * slope.withheld, chance.withheld);
    let widened = (profile.variance + knobs.drift).min(prior_variance());
    let doubts = seen.rules.map((rule) -> { 1.0 - logistic(strength(profile, rule)) });
    let total_doubt = doubts.reduce((acc, doubt) -> { acc + doubt }, 0.0);
    let global = updated(
        profile.ability,
        widened,
        q * total_doubt,
        score,
        information,
    );
    let right = seen.verdict == true;
    let step = profile.step + 1;
    let skills = profile.skills.map((skill) -> {
        let held = logistic(profile.ability + skill.offset);
        let gradient = q * times_in(seen.rules, skill.rule) * (1.0 - held);
        let own = updated(
            skill.offset,
            (skill.variance + knobs.drift).min(prior_rule_variance()),
            gradient,
            score,
            information,
        );
        if (!seen.rules.includes(skill.rule)) {
            return Skill {
                ...skill,
                variance: own.variance,
            };
        }
        Skill {
            ...skill,
            offset: own.mean,
            variance: own.variance,
            highest_right: if (right) {
                skill.highest_right.max(seen.rules.length())
            } else {
                skill.highest_right
            },
            wrong_streak: if (right) { 0 } else { skill.wrong_streak + 1 },
            seen: skill.seen + 1,
            last_step: step,
        }
    });
    let suspicions = profile.suspicions.map((suspicion) -> {
        match (seen.verdict) {
            bool => {
                if (seen.traps.includes(suspicion.model)) {
                    let outcome = if (right) { 1.0 } else { 0.0 };
                    Suspicion {
                        model: suspicion.model,
                        score: suspicion.score + (chance.right - outcome),
                        variance: suspicion.variance + chance.right * (1.0 - chance.right),
                    }
                } else {
                    suspicion
                }
            },
            null => suspicion,
        }
    });
    let next = Profile {
        ability: global.mean,
        variance: global.variance,
        step,
        committed: profile.committed + (if (seen.verdict != null) { 1 } else { 0 }),
        right: profile.right + (if (right) { 1 } else { 0 }),
        held_back: profile.held_back + (if (seen.verdict == null) { 1 } else { 0 }),
        unknown_mass: profile.unknown_mass + (1.0 - q),
        skills,
        suspicions,
        served: served_once_more(profile.served, seen.item),
        quiet: 0,
    };
    let after = next.skills.map((skill) -> { floor_of(next, knobs, skill) });
    let committed = seen.verdict != null;
    let gained = baml.iter.Range.new(0, after.length()).some((i) -> {
        climbed(profile.skills[i], after[i])
            || deepened(profile.skills[i], next.skills[i])
            || (committed && first_met(profile.skills[i], next.skills[i]))
    });
    if (gained) {
        Profile {
            ...next,
            skills: baml.iter.Range.new(0, after.length())
                .map((i) -> {
                    Skill {
                        ...next.skills[i],
                        marked: after[i],
                    }
                })
                .collect(),
            quiet: 0,
        }
    } else {
        Profile {
            ...next,
            quiet: profile.quiet + 1,
        }
    }
}

function served_once_more(served: map<string, int>, item: string) -> map<string, int> throws never {
    let counts: map<string, int> = {};
    for (let key in served.keys()) {
        counts.set(key, served.get(key) ?? 0);
    }
    counts.set(item, (served.get(item) ?? 0) + 1);
    counts
}

function climbed(skill: Skill, floor: float) -> bool throws never {
    match (skill.marked) {
        let marked: float => floor - marked > 0.02,
        null => true,
    }
}

function deepened(before: Skill, after: Skill) -> bool throws never {
    after.highest_right > before.highest_right
}

function first_met(before: Skill, after: Skill) -> bool throws never {
    before.seen == 0 && after.seen > 0
}

enum Why {
    Continue,
    Mastered,
    Budget,
    Stalled,
}

class Standing {
    why: Why,
    mastered: string[],
    shaky: string[],
    commits_unsure: float?,
    withheld: float,
    suspected: string?,
}

function enough(profile: Profile, knobs: Knobs) -> bool throws never {
    if (knobs.strict) {
        return profile.skills.every((skill) -> { mastered(profile, knobs, skill) });
    }
    let global_floor =
        profile.ability - z_for(knobs.confidence) * baml.Float.sqrt(profile.variance);
    let lag = rule_z(profile, knobs);
    logistic(global_floor) >= knobs.target
        && profile.skills.every((skill) -> {
            skill.seen > 0
                && skill.offset - lag * baml.Float.sqrt(skill.variance) >= 0.0 - knobs.band
        })
}

function standing(profile: Profile, knobs: Knobs) -> Standing throws never {
    let why = if (knobs.practice) {
        if (profile.step >= knobs.budget) {
            Why.Budget
        } else {
            Why.Continue
        }
    } else if (enough(profile, knobs)) {
        Why.Mastered
    } else if (profile.step >= knobs.budget) {
        Why.Budget
    } else if (profile.step >= knobs.minimum && profile.quiet >= knobs.stall_after) {
        Why.Stalled
    } else {
        Why.Continue
    };
    let by_z = profile.suspicions
        .slice(0, profile.suspicions.length())
        .sort_by_key((s) -> { 0.0 - suspicion_z(s) });
    let runner_up = match (by_z.at(1)) {
        let s: Suspicion => suspicion_z(s),
        null => 0.0,
    };
    let suspected = match (by_z.at(0)) {
        let top: Suspicion => {
            let z = suspicion_z(top);
            if (z >= knobs.suspect && z - runner_up >= knobs.clear) {
                top.model
            } else {
                null
            }
        },
        null => null,
    };
    let shaky = profile.skills
        .filter((skill) -> { !mastered(profile, knobs, skill) })
        .sort_by_key((skill) -> { floor_of(profile, knobs, skill) })
        .map((skill) -> { skill.rule });
    Standing {
        why,
        mastered: mastered_rules(profile, knobs),
        shaky,
        commits_unsure: if (profile.step > 0) {
            commits(profile, knobs)
        } else {
            null
        },
        withheld: if (profile.step > 0) {
            (profile.step - profile.committed) * 1.0 / (profile.step * 1.0)
        } else {
            0.0
        },
        suspected,
    }
}

function to_teach(profile: Profile) -> string? throws never {
    profile.skills
        .filter((skill) -> { skill.wrong_streak >= 2 })
        .sort_by_key((skill) -> { 0 - skill.wrong_streak })
        .at(0)
        ?.rule
}

class Points {
    right: int,
    wrong: int,
    unsure: int,
}

function points(knobs: Knobs) -> Points throws never {
    let right = 4.0;
    let wrong = (knobs.bar * right / (1.0 - knobs.bar)).iround() catch (e) {
        baml.errors.InvalidArgument => {
            throw baml.panics.Unreachable {
                message: `no finite penalty puts the bar at ${knobs.bar}`,
            };
        },
    };
    Points {
        right: 4,
        wrong: 0 - wrong,
        unsure: 0,
    }
}

function points_for(knobs: Knobs, verdict_correct: bool?) -> int throws never {
    let scale = points(knobs);
    match (verdict_correct) {
        let right: bool => {
            if (right) {
                scale.right
            } else {
                scale.wrong
            }
        },
        null => scale.unsure,
    }
}

class Assessed {
    information: float,
    success: float,
    terms: float,
}

function fit(profile: Profile, knobs: Knobs, scored: Scored) -> float throws never {
    fit_from(worths(profile, knobs, [scored]), knobs, profile, scored)
}

function fit_from(table: Worth[], knobs: Knobs, profile: Profile, scored: Scored) -> float
    throws never
{
    let each = scored.candidate.castings.map((casting) -> { worth_of(table, casting) });
    let exposure = 0.0 - knobs.exposure * ((profile.served.get(scored.item) ?? 0) * 1.0);
    aim_of(
        knobs,
        mean(each.map((a) -> { a.information })),
        mean(each.map((a) -> { a.success })),
    ) + exposure
        + mean(each.map((a) -> { a.terms }))
}

function aim_of(knobs: Knobs, information: float, success: float) -> float throws never {
    if (knobs.inform > 0.0) {
        knobs.inform * baml.Float.ln(information.max(0.000001))
    } else {
        0.0 - 3.0 * (success - knobs.aim).abs()
    }
}

function assessed(profile: Profile, knobs: Knobs, casting: Casting) -> Assessed throws never {
    let rules = casting.rules;
    let traps = casting.traps;
    let inner_unready = rules.length() >= 2 && logistic(strength(profile, rules[0])) < 0.55;
    let readiness = if (inner_unready) { 0.0 - 2.0 } else { 0.0 };
    let all_mastered = rules.length() > 0
        && rules.every((rule) -> {
            match (skill_of(profile, rule)) {
                let skill: Skill => mastered(profile, knobs, skill),
                null => false,
            }
        });
    let due = rules.some((rule) -> {
        match (skill_of(profile, rule)) {
            let skill: Skill => {
                skill.last_step > 0 && profile.step - skill.last_step >= knobs.recheck
            },
            null => false,
        }
    });
    let retired = if (all_mastered && !due) {
        0.0 - 3.0
    } else {
        0.0
    };
    let fresh_enough = rules.every((rule) -> {
        match (skill_of(profile, rule)) {
            let skill: Skill =>
                skill.last_step == 0 || profile.step - skill.last_step >= knobs.rest,
            null => true,
        }
    });
    let recency = if (fresh_enough) { 0.0 } else { 0.0 - 1.5 };
    let suspicion = profile.suspicions
        .filter((s) -> { traps.includes(s.model) })
        .reduce((acc, s) -> { acc.max(suspicion_z(s)) }, 0.0);
    let teaching = match (to_teach(profile)) {
        let rule: string => {
            if (rules.includes(rule)) {
                1.0
            } else {
                0.0
            }
        },
        null => 0.0,
    };
    let order = rules.length();
    let ladder = rules.reduce(
        (acc, rule) -> {
            let skill = skill_of(profile, rule);
            let climbed = match (skill) {
                let s: Skill => climbed_rung(profile, knobs, s),
                null => 0,
            };
            let next_rung = if (climbed == 0) {
                skill?.lowest ?? 1
            } else {
                climbed + 1
            };
            if (order == next_rung) {
                acc + 1.0
            } else if (order > next_rung) {
                acc - 1.5
            } else {
                acc
            }
        },
        0.0,
    );
    let unknown = rules.reduce(
        (acc, rule) -> { acc.max(baml.Float.sqrt(skill_of(profile, rule)?.variance ?? 0.0)) },
        0.0,
    );
    let unmet = rules.some((rule) -> {
        match (skill_of(profile, rule)) {
            let skill: Skill => skill.seen == 0,
            null => false,
        }
    });
    let reaching = if (unmet) { 3.0 } else { 0.0 };
    let underway = rules.some((rule) -> {
        match (skill_of(profile, rule)) {
            let skill: Skill => skill.seen > 0 && !mastered(profile, knobs, skill),
            null => false,
        }
    });
    let finishing = if (underway) { 1.5 } else { 0.0 };
    Assessed {
        information: information(profile, knobs, rules, traps.length()),
        success: predict(profile, knobs, rules, traps.length()),
        terms: readiness
            + retired
            + recency
            + 0.5 * suspicion.min(4.0)
            + teaching
            + 2.0 * unknown
            + reaching
            + ladder
            + finishing,
    }
}

class Worth {
    rules: string[],
    traps: string[],
    assessed: Assessed,
}

function worths(profile: Profile, knobs: Knobs, scored: Scored[]) -> Worth[] throws never {
    let table: Worth[] = [];
    for (let s in scored) {
        for (let casting in s.candidate.castings) {
            let known = table.some((worth) -> {
                worth.rules == casting.rules && worth.traps == casting.traps
            });
            if (!known) {
                table.push(Worth {
                    rules: casting.rules,
                    traps: casting.traps,
                    assessed: assessed(profile, knobs, casting),
                });
            }
        }
    }
    table
}

function worth_of(table: Worth[], casting: Casting) -> Assessed throws never {
    let found = table.find((worth) -> {
        worth.rules == casting.rules && worth.traps == casting.traps
    }) ?? throw baml.panics.Unreachable {
        message: "a casting its table was not built from",
    };
    found.assessed
}

function choose(profile: Profile, knobs: Knobs, scored: Scored[], seed: Seed) -> Scored?
    throws never
{
    let table = worths(profile, knobs, scored);
    pick(
        scored.map((s) -> {
            Scored {
                ...s,
                score: s.score + fit_from(table, knobs, profile, s),
            }
        }),
        seed,
    )
}
