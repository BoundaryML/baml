function exists(path: string) -> bool throws never {
    baml.fs.exists(path) catch (e) {
        baml.errors.Io => false,
    }
}

function repository() -> string? throws never {
    let ascents = ["", "../", "../../", "../../../", "../../../../"];
    ascents
        .flat_map((up) -> { [up, `${up}baml_language/`] })
        .find((prefix) -> {
            exists(`${prefix}TYPE_SYSTEM.md`) && exists(`${prefix}tools/type_quiz/SPEC_GAPS.md`)
        })
}

function read_in(tree: string, relative: string) -> string? throws never {
    baml.fs.read(`${tree}${relative}`) catch (e) {
        baml.errors.Io => null,
        baml.errors.ParseError => null,
    }
}

class Sources {
    spec: string,
    gaps: string,
    divergences: string,
}

function sources() -> Sources? throws never {
    let tree = repository() ?? return null;
    let spec = read_in(tree, "TYPE_SYSTEM.md") ?? return null;
    let gaps = read_in(tree, "tools/type_quiz/SPEC_GAPS.md") ?? return null;
    let divergences = read_in(tree, "tools/type_quiz/COMPILER_DIVERGENCE.md") ?? return null;
    Sources {
        spec,
        gaps,
        divergences,
    }
}

function missing_tree() -> string[] throws never {
    [
        "TYPE_SYSTEM.md and tools/type_quiz/SPEC_GAPS.md were not found together at or above the working directory; run the suite from inside the repository",
    ]
}

test "spec: the repository tree is found from the working directory" {
    assert.is_true(sources() != null)
}

function heading_text(line: string) -> string? throws never {
    if (!line.starts_with("#")) {
        return null;
    }
    let i = 0;
    while (i < line.length() && line.at(i) == "#") {
        i = i + 1;
    }
    line.slice(i, line.length()).trim()
}

function section_body(markdown: string, matches: (string) -> bool throws never) -> string?
    throws never
{
    let lines = markdown.lines();
    let start = baml.iter.Range.new(0, lines.length()).find((i) -> {
        match (heading_text(lines[i])) {
            let h: string => matches(h),
            null => false,
        }
    }) ?? return null;
    let end = baml.iter.Range.new(start + 1, lines.length()).find((i) -> {
        lines[i].starts_with("#")
    }) ?? lines.length();
    lines.slice(start + 1, end).join("\n")
}

function words_of(text: string) -> string throws never {
    text
        .replace_all("\n", " ")
        .replace_all("\r", " ")
        .replace_all("\t", " ")
        .split(" ")
        .filter((word) -> { word.length() > 0 })
        .join(" ")
}

function entry_body(markdown: string, id: string) -> string? throws never {
    section_body(markdown, (h) -> { h == id || h.starts_with(`${id}:`) })
}

function cited(rule: root.engine.Rule) -> string throws never {
    match (rule.spec) {
        let s: root.engine.Section => `TYPE_SYSTEM.md, "${s.heading}"`,
        let g: root.engine.Gap => `SPEC_GAPS.md, ${g.id}`,
    }
}

function citation(rule: root.engine.Rule, sources: Sources) -> string? throws never {
    match (rule.spec) {
        let s: root.engine.Section => { section_body(sources.spec, (h) -> { h == s.heading }) },
        let g: root.engine.Gap => entry_body(sources.gaps, g.id),
    }
}

function misquoted_rules() -> string[] throws never {
    let found = sources() ?? return missing_tree();
    root.bank.rules().flat_map((rule) -> {
        match (citation(rule, found)) {
            let body: string => {
                let words = words_of(body);
                rule.quotes().filter_map((quote) -> {
                    if (words.includes(words_of(quote))) {
                        null
                    } else {
                        `${rule.name}: ${cited(rule)} does not contain "${quote}"`
                    }
                })
            },
            null => [`${rule.name}: ${cited(rule)} names no section or entry`],
        }
    })
}

function unresolved_statuses() -> string[] throws never {
    let found = sources() ?? return missing_tree();
    root.bank.items().filter_map((item) -> {
        match (item.status()) {
            root.engine.Verified => null,
            let d: root.engine.CompilerDiverges => {
                if (entry_body(found.divergences, d.divergence) != null) {
                    null
                } else {
                    `${item.id()}: no entry ${d.divergence} in COMPILER_DIVERGENCE.md`
                }
            },
            let s: root.engine.SpecOnly => {
                if (entry_body(found.gaps, s.gap) != null) {
                    null
                } else {
                    `${item.id()}: no entry ${s.gap} in SPEC_GAPS.md`
                }
            },
        }
    })
}

function citation_check_tells_a_paraphrase_apart() -> bool throws never {
    let found = sources() ?? return false;
    let real = root.bank.never_bottom_rule();
    let paraphrase = root.engine.Rule {
        ...real,
        quote: "never is the bottom type of BAML",
    };
    let body = citation(real, found) ?? return false;
    let words = words_of(body);
    words.includes(words_of(real.quote)) && !words.includes(words_of(paraphrase.quote))
}

function composite_statements_mark_their_elisions() -> bool throws never {
    let single = root.bank.never_bottom_rule();
    let composite = root.bank.unknown_absorbs();
    single.statement() == single.quote
        && composite.quotes().length() == 2
        && composite.statement() == `${composite.quote} … ${composite.more[0]}`
}

test "spec: the citation check tells a quote from a paraphrase" {
    assert.is_true(citation_check_tells_a_paraphrase_apart())
}

test "spec: a composite rule reads as one statement" {
    assert.is_true(composite_statements_mark_their_elisions())
}

test "spec: every rule's words are found in the section or entry it cites" {
    assert.equal(misquoted_rules().join("\n"), "")
}

test "spec: every diverging or spec-only item cites a ledger entry" {
    assert.equal(unresolved_statuses().join("\n"), "")
}

function fact_shaped_functions() -> string[] throws never {
    let derived = root.engine.Rolled<root.algebra.Derivation>.type();
    let seed = root.engine.Seed.type();
    let functions = reflect.Package.current().functions();
    functions.keys().collect().filter((name) -> {
        match (functions.get(name)) {
            let f: reflect.Function => {
                let params = f.params();
                f.return_type() == derived && params.length() == 1 && params[0].type == seed
            },
            null => false,
        }
    })
}

function local_name(qualified: string) -> string throws never {
    match (qualified.last_index_of(".")) {
        let i: int => qualified.slice(i + 1, qualified.length()),
        null => qualified,
    }
}

function unregistered_facts() -> string[] throws never {
    let registered = root.bank.facts().map((f) -> { f.name }).concat(
        root.bank.fact_helpers(),
    );
    fact_shaped_functions().filter((name) -> { !registered.includes(local_name(name)) })
}

function misnamed_facts() -> string[] throws never {
    let shaped = fact_shaped_functions().map((name) -> { local_name(name) });
    root.bank.facts().filter_map((f) -> {
        if (shaped.includes(f.name)) {
            null
        } else {
            `${f.name}: no fact generator function of that name`
        }
    })
}

test "facts: every fact-shaped function is registered" {
    assert.equal(unregistered_facts().join("\n"), "")
}

test "facts: every registered fact names its generator" {
    assert.equal(misnamed_facts().join("\n"), "")
}

test "facts: reflection sees the generators" {
    assert.is_true(fact_shaped_functions().length() >= 20)
}

function registry_is_populated() -> bool throws never {
    root.bank.items().length() > 0
        && root.bank.facts().length() > 0
        && root.bank.rules().length() > 0
        && root.bank.models().length() > 0
}

test "bank: the registry is not empty" {
    assert.is_true(registry_is_populated())
}

type RuleFn = () -> root.engine.Rule throws never;

function rule_shaped_functions() -> string[] throws never {
    let produces = root.engine.Rule.type();
    let functions = reflect.Package.current().functions();
    functions.keys().collect().filter((name) -> {
        match (functions.get(name)) {
            let f: reflect.Function => { f.return_type() == produces && f.params().length() == 0 },
            null => false,
        }
    })
}

function rule_generator(package: reflect.Package, name: string) -> RuleFn? throws never {
    package.find_function<RuleFn>(name) catch (e) {
        reflect.errors.CompilationError => null,
    }
}

function unregistered_rules() -> string[] throws never {
    let package = reflect.Package.current();
    let registered = root.bank.rules().map((r) -> { r.name });
    rule_shaped_functions().filter_map((name) -> {
        let produce: RuleFn =
            rule_generator(package, name) ?? return `${name}: produces a rule but cannot be called`;
        let produced = produce().name;
        if (registered.includes(produced)) {
            null
        } else {
            `${name}: produces rule ${produced}, which rules() omits`
        }
    })
}

test "rules: every rule generator is registered" {
    assert.equal(unregistered_rules().join("\n"), "")
}

test "rules: reflection sees the generators" {
    assert.is_true(rule_shaped_functions().length() >= 20)
}

function own_traces() -> string[][] throws never {
    let from_facts = root.bank.facts().flat_map((fact) -> {
        baml.iter.Range.new(0, 4)
            .filter_map((i) -> {
                let drawn = root.bank.draw_flow(
                    fact,
                    root.algebra.all_sites(),
                    root.engine.seed_for(`flow/${fact.name}`, i),
                ) ?? return null;
                own_rules(root.bank.flowed(drawn, drawn.reversed).case)
            })
            .collect()
    });
    let from_items = root.bank.items().flat_map((item) -> {
        let id = item.id();
        baml.iter.Range.new(0, 4)
            .filter_map((i) -> {
                let candidate =
                    root.engine.generate(item, root.engine.seed_for(id, i)) ?? return null;
                own_rules(candidate.case)
            })
            .collect()
    });
    from_facts.concat(from_items)
}

function own_rules(case: root.engine.Case) -> string[] throws never {
    case.trace
        .map((claim) -> { claim.rule.name })
        .filter((name) -> { !root.bank.is_site_rule(name) })
}

function shortest_conclusion(rule: string, traces: string[][]) -> int? throws never {
    traces
        .filter_map((trace) -> {
            if (trace.at(-1) == rule) {
                trace.length()
            } else {
                null
            }
        })
        .sort_by_key((n) -> { n })
        .at(0)
}

function rules_without_a_short_case() -> string[] throws never {
    let traces = own_traces();
    root.bank.rules().filter_map((rule) -> {
        if (root.bank.is_site_rule(rule.name)) {
            return null;
        }
        match (shortest_conclusion(rule.name, traces)) {
            let n: int => {
                if (n <= 2) {
                    null
                } else {
                    `${rule.name}: the shortest case concluding it uses ${n} rules`
                }
            },
            null => `${rule.name}: no item concludes with it`,
        }
    })
}

function wrapping_rules() -> string[] throws never {
    let traces = own_traces();
    root.bank.rules().filter_map((rule) -> {
        match (shortest_conclusion(rule.name, traces)) {
            let n: int => {
                if (n == 1) {
                    null
                } else {
                    rule.name
                }
            },
            null => null,
        }
    })
}

function miscategorised_rules() -> string[] throws never {
    let wrapping = wrapping_rules();
    root.bank.rules().filter_map((rule) -> {
        let wraps = wrapping.includes(rule.name);
        let variance = rule.name.starts_with("variance/");
        if (wraps == variance) {
            null
        } else if (wraps) {
            `${rule.name}: never stands alone, but is not a variance rule`
        } else {
            `${rule.name}: a variance rule, but stands alone`
        }
    })
}

test "rules: every rule concludes a case of at most two rules" {
    assert.equal(rules_without_a_short_case().join("\n"), "")
}

test "rules: a rule needs something to wrap exactly when it is about variance" {
    assert.equal(miscategorised_rules().join("\n"), "")
}

function compiles(source: string) -> bool throws never {
    root.engine.agrees(root.engine.verify(root.engine.Case {
        files: { "case.baml": source },
        key: root.engine.Compiles { tests: [] },
        trace: [],
    }))
}

function illegal_names() -> string[] throws never {
    let types = root.bank.type_names().filter_map((n) -> {
        if (compiles(`class ${n} {\n}\n`)) {
            null
        } else {
            `type name ${n}`
        }
    });
    let functions = root.bank.function_names().filter_map((n) -> {
        if (compiles(`function ${n}() -> void {\n}\n`)) {
            null
        } else {
            `function name ${n}`
        }
    });
    let bindings = root.bank.binding_names().filter_map((n) -> {
        if (compiles(`function f(${n}: int) -> int {\n    ${n}\n}\n`)) {
            null
        } else {
            `binding name ${n}`
        }
    });
    types.concat(functions).concat(bindings)
}

test "names: every pool entry is a legal identifier of its kind" {
    assert.equal(illegal_names().join("\n"), "")
}

function source_of(case: root.engine.Case) -> string throws never {
    case.files.get("case.baml")
        ?? throw baml.panics.Unreachable {
            message: "every flow case is one file named case.baml",
        }
}

function letters(source: string) -> int[] throws never {
    source
        .to_utf8()
        .to_array()
        .filter((byte) -> { byte != 40 && byte != 41 })
        .sort_by_key((byte) -> { byte })
}

function pairing_faults(candidate: root.engine.Candidate, foil: root.engine.Foil) -> string[]
    throws never
{
    let case = candidate.case;
    let same_answer: string[] = if (
        root.engine.verdict_kind(case.key) == root.engine.verdict_kind(foil.case.key)
    ) {
        ["both programs answer the same way"]
    } else {
        []
    };
    let rewritten: string[] = if (letters(source_of(case)) != letters(source_of(foil.case))) {
        [
            `the two programs are not the same characters:\n${source_of(case)}\nagainst\n${source_of(foil.case)}`,
        ]
    } else {
        []
    };
    let shared = root.engine.shared_claims([case.trace, foil.case.trace]);
    let parting: string[] = if (shared.length() != case.trace.length() - 1) {
        [
            `their explanations part at claim ${shared.length()} of ${case.trace.length()}`,
        ]
    } else {
        []
    };
    same_answer.concat(rewritten).concat(parting)
}

class Pairing {
    item: string,
    paired: bool,
    faults: string[],
}

function pairings(seeds: int) -> Pairing[] throws never {
    root.bank.items().flat_map((item) -> {
        let id = item.id();
        baml.iter.Range.new(0, seeds)
            .filter_map((i) -> {
                let seed = root.engine.seed_for(id, i);
                let candidate = root.engine.generate(item, seed) ?? return null;
                match (root.engine.foil_of(item, seed)) {
                    let foil: root.engine.Foil => {
                        Pairing {
                            item: id,
                            paired: true,
                            faults: pairing_faults(candidate, foil),
                        }
                    },
                    null => Pairing {
                        item: id,
                        paired: false,
                        faults: [],
                    },
                }
            })
            .collect()
    })
}

function pairing_report() -> string throws never {
    let found = pairings(4);
    let paired = found.filter((p) -> { p.paired }).length();
    let faults = found.flat_map((p) -> {
        p.faults.map((fault) -> { `${p.item}: ${fault}` })
    });
    let ids = root.bank.items().map((item) -> { item.id() });
    let pairing = ids.filter((id) -> { found.some((p) -> { p.item == id && p.paired }) });
    let mixed = pairing.filter((id) -> { found.some((p) -> { p.item == id && !p.paired }) });
    `cases=${found.length()} paired=${paired} items=${pairing.length()} of ${ids.length()} mixed=${mixed} faults=${faults.join(", ")}`
}

function trap_faults(seeds: int) -> string[] throws never {
    root.bank.facts().flat_map((fact) -> {
        baml.iter.Range.new(0, seeds)
            .flat_map((i) -> {
                let seed = root.engine.seed_for(`flow/${fact.name}`, i);
                let none: string[] = [];
                let drawn =
                    root.bank.draw_flow(fact, root.algebra.all_sites(), seed) ?? return none;
                let one = root.bank.flowed(drawn, drawn.reversed);
                let traps = root.bank.flow_traps(drawn.d, one.cast);
                let compiles =
                    root.engine.verdict_kind(one.case.key) == root.engine.VerdictKind.Compiles;
                root.bank.beliefs(drawn.d).filter_map((belief) -> {
                    let says = root.bank.predicted(belief, one.cast) ?? return null;
                    let listed = traps.some((id) -> { id == belief.model });
                    if (listed == (says != compiles)) {
                        null
                    } else if (listed) {
                        `${fact.name}#${i} ${belief.model}: listed, but it answers as the key does`
                    } else {
                        `${fact.name}#${i} ${belief.model}: answers against the key, but is not listed`
                    }
                })
            })
            .collect()
    })
}

test "traps: a case names exactly the models its own site would fool" {
    assert.equal(trap_faults(8).join("\n"), "")
}

function trap_witness() -> string throws never {
    let found = root.bank.facts().filter_map((fact) -> {
        if (fact.name != "identity") {
            return null;
        }
        baml.iter.Range.new(0, 16)
            .filter_map((i) -> {
                let seed = root.engine.seed_for(`flow/${fact.name}`, i);
                let drawn =
                    root.bank.draw_flow(fact, root.algebra.all_sites(), seed) ?? return null;
                if (drawn.site != root.algebra.SiteKind.Coherence) {
                    return null;
                }
                let one = root.bank.flowed(drawn, drawn.reversed);
                `compiles=${one.cast.compiles} traps=${root.bank.flow_traps(drawn.d, one.cast)}`
            })
            .collect()
            .at(0)
    });
    found.at(0) ?? "no coherence case drawn"
}

test "traps: nobody is fooled by a conflict every model predicts" {
    assert.equal(trap_witness(), "compiles=false traps=[]")
}

test "pairs: every foil is the same program a step away, answering the other way" {
    assert.equal(
        pairing_report(),
        "cases=168 paired=88 items=22 of 42 mixed=[] faults=",
    )
}

function items_answering_report() -> string throws never {
    let counted = root.bank
        .items()
        .filter((item) -> { item.status() is root.engine.Verified })
        .map((item) -> {
            let id = item.id();
            let produced = baml.iter.Range.new(0, 8)
                .filter_map((i) -> {
                    root.engine.generate(item, root.engine.seed_for(id, i))
                })
                .collect();
            let compiled = produced
                .filter((candidate) -> {
                    root.engine.verdict_kind(candidate.case.key) == root.engine.VerdictKind.Compiles
                })
                .length();
            if (compiled == 0) {
                "never"
            } else if (compiled == produced.length()) {
                "always"
            } else {
                "both"
            }
        });
    let of = ["always", "never", "both"].map((kind) -> {
        `${kind}=${counted.filter((c) -> {
            c == kind
        }).length()}`
    });
    of.join(" ")
}

function depth_report() -> string throws never {
    let depths = root.bank
        .items()
        .filter((item) -> { item.status() is root.engine.Verified })
        .flat_map((item) -> {
            let id = item.id();
            baml.iter.Range.new(0, 8)
                .filter_map((i) -> {
                    let candidate =
                        root.engine.generate(item, root.engine.seed_for(id, i)) ?? return null;
                    root.tracer_rules(candidate.case).length()
                })
                .collect()
        });
    let deepest = depths.reduce((acc, got) -> { acc.max(got) }, 0);
    let spread = baml.iter.Range.new(0, deepest + 1)
        .map((d) -> {
            `${d}:${depths.filter((got) -> {
                got == d
            }).length()}`
        })
        .collect();
    `cases=${depths.length()} rules=${spread}`
}

test "bank: nearly every case it can draw turns on a single rule" {
    assert.equal(
        depth_report(),
        `cases=328 rules=["0:0", "1:264", "2:32", "3:16", "4:8", "5:8"]`,
    )
}

function sites_reached_report() -> string throws never {
    let concluded = root.bank
        .items()
        .filter((item) -> { item.status() is root.engine.Verified })
        .flat_map((item) -> {
            let id = item.id();
            baml.iter.Range.new(0, 8)
                .filter_map((i) -> {
                    let candidate =
                        root.engine.generate(item, root.engine.seed_for(id, i)) ?? return null;
                    let last = candidate.case.trace.at(-1) ?? return null;
                    last.rule.name
                })
                .collect()
        });
    let coherence = concluded
        .filter((name) -> { name == root.bank.coherence_at_most_one().name })
        .length();
    let flow = concluded
        .filter((name) -> { name == root.bank.flow_requires_subtype().name })
        .length();
    `coherence=${coherence} flow=${flow} other=${concluded.length() - coherence - flow}`
}

test "bank: the coherence site takes the smaller share of the bank's cases" {
    assert.equal(sites_reached_report(), "coherence=5 flow=315 other=8")
}

test "bank: every item answers both ways" {
    assert.equal(items_answering_report(), "always=0 never=0 both=41")
}

function unverified_facts(seeds: int) -> string[] throws never {
    root.bank.shapes().flat_map((shape) -> {
        let members = shape.members();
        let id = `flow/${shape.name}`;
        baml.iter.Range.new(0, seeds)
            .flat_map((i) -> {
                let none: string[] = [];
                let dealt = root.bank
                    .deal(shape, root.algebra.all_sites(), root.engine.seed_for(id, i))
                    ?? return none;
                baml.iter.Range.new(0, dealt.all.length())
                    .collect()
                    .flat_map((m) -> {
                        [false, true].filter_map((reversed) -> {
                            let case = root.bank.flowed(dealt.all[m], reversed).case;
                            let outcome = root.engine.verify(case);
                            if (root.engine.agrees(outcome)) {
                                null
                            } else {
                                `${members[m].name}#${i} reversed=${reversed}: ${outcome}`
                            }
                        })
                    })
            })
            .collect()
    })
}

test "bank: every fact the bank can serve agrees with the compiler" {
    assert.equal(unverified_facts(3).join("\n"), "")
}
