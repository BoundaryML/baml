class Surfaced {
    fact: string,
    compiles: bool,
    features: string[],
}

function note(out: string[], feature: string) -> void throws never {
    if (!out.includes(feature)) {
        out.push(feature);
    }
}

function gather_kinds(ty: root.algebra.Ty, seen: string[], out: string[]) -> void throws never {
    match (ty) {
        let p: root.algebra.Prim => {
            note(out, "kind:prim");
            note(out, `prim:${root.algebra.render(p)}`);
        },
        root.algebra.Never => note(out, "kind:never"),
        root.algebra.Top => note(out, "kind:unknown"),
        let l: root.algebra.Lit => {
            note(out, "kind:literal");
            match (l.value) {
                let i: int => note(out, "lit:int"),
                let s: string => note(out, "lit:string"),
                let b: bool => note(out, "lit:bool"),
            }
        },
        root.algebra.EnumLit => {
            note(out, "kind:enum");
            note(out, "kind:enum-literal");
        },
        let u: root.algebra.Union => {
            note(out, "kind:union");
            let has_null = u.members().some((m) -> {
                match (m) {
                    let p: root.algebra.Prim => p.kind == root.algebra.PrimKind.Null,
                    root.algebra.Never
                    | root.algebra.Top
                    | root.algebra.Lit
                    | root.algebra.EnumLit
                    | root.algebra.Union
                    | root.algebra.Array
                    | root.algebra.Map
                    | root.algebra.Fn
                    | root.algebra.Class
                    | root.algebra.Enum
                    | root.algebra.Iface
                    | root.algebra.Alias
                    | root.algebra.Var => { false },
                }
            });
            if (has_null) {
                note(out, "kind:optional");
            }
        },
        root.algebra.Array => note(out, "kind:array"),
        root.algebra.Map => note(out, "kind:map"),
        let f: root.algebra.Fn => {
            note(out, "kind:function");
            if (f.named.some((n) -> { n.optional })) {
                note(out, "kind:named-optional");
            }
        },
        let c: root.algebra.Class => {
            note(out, "kind:class");
            if (c.args.length() > 0) {
                note(out, "kind:generic-args");
            }
            if (c.decl.impls.length() > 0) {
                note(out, "decl:implements");
            }
            if (!seen.includes(c.decl.name)) {
                seen.push(c.decl.name);
                for (let field in c.decl.fields) {
                    gather_kinds(field.ty, seen, out);
                }
            }
        },
        root.algebra.Enum => note(out, "kind:enum"),
        let i: root.algebra.Iface => {
            note(out, "kind:interface");
            if (i.pins.length() > 0) {
                note(out, "kind:pins");
            }
            if (i.decl.bounds.length() > 0) {
                note(out, "decl:requires");
            }
        },
        let a: root.algebra.Alias => {
            if (root.algebra.is_recursive(a.decl)) {
                note(out, "kind:alias-recursive");
            } else {
                note(out, "kind:alias");
            }
            if (!seen.includes(a.decl.name)) {
                seen.push(a.decl.name);
                gather_kinds(a.decl.body, seen, out);
            }
        },
        let v: root.algebra.Var => {
            note(out, "kind:typevar");
            match (v.bound) {
                let b: root.algebra.Iface => {
                    note(out, "kind:typevar-bounded");
                    gather_kinds(b, seen, out);
                },
                null => {},
            }
        },
    }
    for (let child in root.algebra.children(ty)) {
        gather_kinds(child, seen, out);
    }
}

function text_features(source: string) -> string[] throws never {
    [
        "implement",
        "interface",
        "extends",
        "class ",
        "enum ",
        "type ",
        "->",
        "|",
        "[]",
        "map<",
        "?",
        "never",
        "unknown",
        "throws",
        "<",
    ]
    .filter((word) -> { source.includes(word) })
    .map((word) -> { `text:${word}` })
}

function pair_features(source: string, target: string) -> string[] throws never {
    if (source == target) {
        ["pair:same-spelling"]
    } else if (target.includes(source)) {
        ["pair:source-within-target"]
    } else if (source.includes(target)) {
        ["pair:target-within-source"]
    } else {
        []
    }
}

function surface_of(cast: root.bank.Cast, source: string) -> string[] throws never {
    let out: string[] = [];
    let seen: string[] = [];
    note(out, `site:${root.algebra.site_phrase(cast.site)}`);
    gather_kinds(cast.flow.source, seen, out);
    gather_kinds(cast.flow.target, seen, out);
    let spelled = pair_features(
        root.algebra.render(cast.flow.source),
        root.algebra.render(cast.flow.target),
    );
    for (let feature in spelled) {
        note(out, feature);
    }
    for (let feature in text_features(source)) {
        note(out, feature);
    }
    out
}

function surfaced(seeds: int) -> Surfaced[] throws never {
    root.bank.facts().flat_map((fact) -> {
        baml.iter.Range.new(0, seeds)
            .filter_map((i) -> {
                let seed = root.engine.seed_for(`flow/${fact.name}`, i);
                let drawn =
                    root.bank.draw_flow(fact, root.algebra.all_sites(), seed) ?? return null;
                let one = root.bank.flowed(drawn, drawn.reversed);
                Surfaced {
                    fact: fact.name,
                    compiles: one.cast.compiles,
                    features: surface_of(one.cast, source_of(one.case)),
                }
            })
            .collect()
    })
}

class Tell {
    feature: string,
    n: int,
    compiling: int,
}

function lean(tell: Tell, total: int, compiling: int) -> int throws never {
    (percent_of(tell.compiling, tell.n) - percent_of(compiling, total)).abs()
}

function carriers(cases: Surfaced[], feature: string) -> string throws never {
    let with_f = cases.filter((c) -> { c.features.includes(feature) });
    let none: string[] = [];
    let names = with_f.map((c) -> { c.fact }).reduce(
        (acc, name) -> {
            if (acc.includes(name)) {
                acc
            } else {
                acc.concat([name])
            }
        },
        none,
    );
    names
        .map((name) -> {
            let of = with_f.filter((c) -> { c.fact == name });
            let compiled = of.filter((c) -> { c.compiles }).length();
            `${name} ${percent_of(compiled, of.length())}% of ${of.length()}`
        })
        .join(", ")
}

function leaning_features(seeds: int, support: int, bar: int, carried: bool) -> string
    throws never
{
    leaning_of(surfaced(seeds), support, bar, carried)
}

function leaning_of(cases: Surfaced[], support: int, bar: int, carried: bool) -> string
    throws never
{
    let total = cases.length();
    let compiling = cases.filter((c) -> { c.compiles }).length();
    let counts: map<string, Tell> = {};
    for (let c in cases) {
        for (let feature in c.features) {
            let prior = counts.get(feature)
                ?? Tell {
                    feature,
                    n: 0,
                    compiling: 0,
                };
            counts.set(feature, Tell {
                feature,
                n: prior.n + 1,
                compiling: prior.compiling + if (c.compiles) { 1 } else { 0 },
            });
        }
    }
    let leaning = counts
        .values()
        .collect()
        .filter((t) -> { t.n >= support && lean(t, total, compiling) > bar })
        .sort_by_key((t) -> {
            (100 - lean(t, total, compiling)) * 100000 + (total - t.n)
        })
        .map((t) -> {
            let leans = `${t.feature} ${percent_of(t.compiling, t.n)}% of ${t.n}`;
            if (carried) {
                `${leans} <- ${carriers(cases, t.feature)}`
            } else {
                leans
            }
        });
    `compiles=${percent_of(compiling, total)}% of ${total} leaning=${leaning}`
}

test "tells: the surface leans in the two places recorded here and nowhere else" {
    assert.equal(
        leaning_features(128, 100, 10, false),
        `compiles=50% of 7424 leaning=["pair:same-spelling 90% of 440", "pair:source-within-target 75% of 835"]`,
    )
}

function telling_profile() -> root.engine.Profile throws never {
    let knobs = root.engine.Knobs {
        ...root.engine.default_knobs(),
        practice: true,
        budget: 12,
    };
    sit(typescripter, knobs, 5).profile
}

function selection_view(
    item: string,
    seed: root.engine.Seed,
    candidate: root.engine.Candidate,
    profile: root.engine.Profile,
) -> string throws never {
    let score = root.engine.score_of(candidate, root.bank.default_weights()) ?? return "capped";
    let scored = root.engine.Scored {
        item,
        seed,
        candidate,
        score,
    };
    `score=${score} fit=${root.engine.fit(profile, root.engine.default_knobs(), scored)}`
}

function outcomes_told_apart(seeds: int) -> string throws never {
    let profile = telling_profile();
    let found = root.bank.shapes().flat_map((shape) -> {
        let item = `flow/${shape.name}`;
        baml.iter.Range.new(0, seeds)
            .filter_map((i) -> {
                let seed = root.engine.seed_for(item, i);
                let dealt = root.bank.deal(shape, root.algebra.all_sites(), seed) ?? return null;
                let outcomes = baml.iter.Range.new(0, dealt.all.length())
                    .collect()
                    .flat_map((chosen) -> {
                        [false, true].map((reversed) -> {
                            root.bank.candidate_of(dealt.all, chosen, reversed)
                        })
                    });
                let views = outcomes.map((candidate) -> {
                    selection_view(item, seed, candidate, profile)
                });
                let blind = views.every((view) -> { view == views[0] })
                    && outcomes.every((candidate) -> {
                        candidate.castings == outcomes[0].castings
                    });
                let differ =
                    outcomes.some((candidate) -> { candidate.served != outcomes[0].served });
                if (blind) {
                    if (differ) {
                        "differs"
                    } else {
                        "same"
                    }
                } else {
                    `${shape.name}#${i}`
                }
            })
            .collect()
    });
    let seen_apart = found.filter((f) -> { f != "differs" && f != "same" });
    `told_apart=${seen_apart} outcomes_that_differ=${found.filter((f) -> {
        f == "differs"
    }).length()} of ${found.length()}`
}

test "selection: whichever way a draw's coins fall, it makes the same of it" {
    assert.equal(
        outcomes_told_apart(8),
        "told_apart=[] outcomes_that_differ=194 of 320",
    )
}

function served_misread(seeds: int) -> string[] throws never {
    root.bank.items().flat_map((item) -> {
        let id = item.id();
        baml.iter.Range.new(0, seeds)
            .filter_map((i) -> {
                let candidate =
                    root.engine.generate(item, root.engine.seed_for(id, i)) ?? return null;
                if (candidate.served.rules == root.tracer_rules(candidate.case)) {
                    null
                } else {
                    `${id}#${i}: ${candidate.served.rules} against ${root.tracer_rules(candidate.case)}`
                }
            })
            .collect()
    })
}

test "selection: a casting holds the rules the tracer reads off its case" {
    assert.equal(served_misread(8).join("\n"), "")
}
