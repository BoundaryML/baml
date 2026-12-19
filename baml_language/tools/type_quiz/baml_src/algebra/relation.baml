enum Relation {
    Sub,
    Super,
    Equiv,
    Unrelated,
}

class Undecided {}

type Knowledge = Relation | Undecided;

function decided(k: Knowledge) -> Relation? throws never {
    match (k) {
        let r: Relation => r,
        Undecided => null,
    }
}

class Asserted {
    rule: root.engine.Rule,
    left: Ty,
    right: Ty,
    relation: Relation,
}

class Transferred {
    rule: root.engine.Rule,
    left: Ty,
    right: Ty,
    transfer: (Knowledge) -> Knowledge throws never,
}

type Step = Asserted | Transferred;

function step_rule(step: Step) -> root.engine.Rule throws never {
    match (step) {
        let a: Asserted => a.rule,
        let t: Transferred => t.rule,
    }
}

function step_left(step: Step) -> Ty throws never {
    match (step) {
        let a: Asserted => a.left,
        let t: Transferred => t.left,
    }
}

function step_right(step: Step) -> Ty throws never {
    match (step) {
        let a: Asserted => a.right,
        let t: Transferred => t.right,
    }
}

class Derivation {
    head: Asserted,
    rest: Transferred[],
}

function steps(d: Derivation) -> Step[] throws never {
    let head: Step[] = [d.head];
    head.concat(d.rest.map((t) -> {
        let s: Step = t;
        s
    }))
}

function last_step(d: Derivation) -> Step throws never {
    let fallback: Step = d.head;
    steps(d).at(-1) ?? fallback
}

function left_of(d: Derivation) -> Ty throws never {
    step_left(last_step(d))
}

function right_of(d: Derivation) -> Ty throws never {
    step_right(last_step(d))
}

class Judged {
    step: Step,
    after: Knowledge,
}

function judgments(d: Derivation, model: Model?) -> Judged[] throws never {
    let first: Knowledge = believed(model, d.head) ?? d.head.relation;
    let start: Judged[] = [
        Judged {
            step: d.head,
            after: first,
        },
    ];
    d.rest.reduce(
        (acc, t) -> {
            let current = acc.at(-1)?.after ?? first;
            let after = transferred(model, t, current) ?? (t.transfer)(current);
            acc.concat([Judged { step: t, after }])
        },
        start,
    )
}

function trajectory(d: Derivation, model: Model?) -> Knowledge[] throws never {
    judgments(d, model).map((j) -> { j.after })
}

function knowledge(d: Derivation) -> Knowledge throws never {
    last_state(trajectory(d, null))
}

function under(d: Derivation, model: Model) -> Knowledge throws never {
    last_state(trajectory(d, model))
}

function last_state(states: Knowledge[]) -> Knowledge throws never {
    states.at(-1)
        ?? throw baml.panics.Unreachable {
            message: "a trajectory with no states",
        }
}

function flips(d: Derivation) -> int throws never {
    let states = trajectory(d, null);
    baml.iter.Range.new(1, states.length()).reduce(
        (count, i) -> {
            let flipped = match (states[i]) {
                Relation.Sub => states[i - 1] == Relation.Super,
                Relation.Super => states[i - 1] == Relation.Sub,
                Relation.Equiv | Relation.Unrelated | Undecided => false,
            };
            if (flipped) {
                count + 1
            } else {
                count
            }
        },
        0,
    )
}

function screens(transfer: (Knowledge) -> Knowledge throws never) -> bool throws never {
    let from_sub = transfer(Relation.Sub);
    from_sub == transfer(Relation.Super) && from_sub == transfer(Relation.Unrelated)
}

function transfer_decides(into: Knowledge) -> bool throws never {
    into != Relation.Equiv
}

function bearing_of(judged: Judged[]) -> bool[] throws never {
    let cut = baml.iter.Range.new(1, judged.length()).reduce(
        (acc, i) -> {
            let into = judged[i - 1].after;
            match (judged[i].step) {
                let t: Transferred => {
                    if (screens(t.transfer) && into != Relation.Equiv) {
                        i
                    } else {
                        acc
                    }
                },
                Asserted => acc,
            }
        },
        0,
    );
    baml.iter.Range.new(0, judged.length())
        .map((i) -> {
            if (i < cut) {
                return false;
            }
            if (i == 0) {
                return true;
            }
            match (judged[i].step) {
                Transferred => transfer_decides(judged[i - 1].after),
                Asserted => true,
            }
        })
        .collect()
}

function claims(d: Derivation) -> root.engine.Claim[] throws never {
    let judged = judgments(d, null);
    let bearing = bearing_of(judged);
    baml.iter.Range.new(0, judged.length())
        .map((i) -> {
            root.engine.Claim {
                rule: step_rule(judged[i].step),
                instance: instance_of(judged[i]),
                bearing: bearing[i],
            }
        })
        .collect()
}

function instance_of(j: Judged) -> string throws never {
    let sentence = relates(step_left(j.step), step_right(j.step), j.after);
    match (j.step) {
        Asserted => sentence,
        Transferred => `so ${sentence}`,
    }
}

function relates(a: Ty, b: Ty, k: Knowledge) -> string throws never {
    let l = `\`${render(a)}\``;
    let r = `\`${render(b)}\``;
    match (k) {
        Relation.Sub => `${l} is a strict subtype of ${r}`,
        Relation.Super => `${l} is a strict supertype of ${r}`,
        Relation.Equiv => `${l} and ${r} are the same type`,
        Relation.Unrelated => `neither of ${l} and ${r} is a subtype of the other`,
        Undecided => `how ${l} relates to ${r} does not follow`,
    }
}

function mirror(r: Relation) -> Relation throws never {
    match (r) {
        Relation.Sub => Relation.Super,
        Relation.Super => Relation.Sub,
        Relation.Equiv => Relation.Equiv,
        Relation.Unrelated => Relation.Unrelated,
    }
}

function flip(k: Knowledge) -> Knowledge throws never {
    match (k) {
        let r: Relation => mirror(r),
        Undecided => Undecided {},
    }
}

function covariant(k: Knowledge) -> Knowledge throws never {
    k
}

function contravariant(k: Knowledge) -> Knowledge throws never {
    flip(k)
}

function invariant(k: Knowledge) -> Knowledge throws never {
    match (k) {
        Relation.Sub | Relation.Super | Relation.Unrelated => Relation.Unrelated,
        Relation.Equiv => Relation.Equiv,
        Undecided => Undecided {},
    }
}

function absorbing(k: Knowledge) -> Knowledge throws never {
    match (k) {
        Relation.Sub => Relation.Sub,
        Relation.Super => Relation.Super,
        Relation.Equiv => Relation.Equiv,
        Relation.Unrelated | Undecided => Undecided {},
    }
}

function undecided(k: Knowledge) -> Knowledge throws never {
    Undecided {}
}

function flows(k: Relation) -> bool throws never {
    match (k) {
        Relation.Sub | Relation.Equiv => true,
        Relation.Super | Relation.Unrelated => false,
    }
}

function pair(left: Ty, right: Ty, relation: Relation, rule: root.engine.Rule) -> Derivation
    throws never
{
    Derivation {
        head: Asserted {
            rule,
            left,
            right,
            relation,
        },
        rest: [],
    }
}

function then(
    d: Derivation,
    rule: root.engine.Rule,
    left: Ty,
    right: Ty,
    transfer: (Knowledge) -> Knowledge throws never,
) -> Derivation throws never {
    Derivation {
        head: d.head,
        rest: d.rest.concat([
            Transferred {
                rule,
                left,
                right,
                transfer,
            },
        ]),
    }
}

function in_array(d: Derivation, rule: root.engine.Rule) -> Derivation throws never {
    then(
        d,
        rule,
        Array.new(left_of(d)),
        Array.new(right_of(d)),
        invariant,
    )
}

function in_map_value(d: Derivation, rule: root.engine.Rule) -> Derivation throws never {
    then(
        d,
        rule,
        Map.new(left_of(d)),
        Map.new(right_of(d)),
        invariant,
    )
}

function in_class_arg(d: Derivation, decl: ClassDecl, rule: root.engine.Rule) -> Derivation
    throws never
{
    then(
        d,
        rule,
        Class.new(decl, [left_of(d)]),
        Class.new(decl, [right_of(d)]),
        invariant,
    )
}

function in_fn_param(d: Derivation, ret: Ty, rule: root.engine.Rule) -> Derivation throws never {
    then(
        d,
        rule,
        Fn.new([left_of(d)], [], ret, Never {}),
        Fn.new([right_of(d)], [], ret, Never {}),
        contravariant,
    )
}

function in_fn_return(d: Derivation, rule: root.engine.Rule) -> Derivation throws never {
    then(
        d,
        rule,
        Fn.new([], [], left_of(d), Never {}),
        Fn.new([], [], right_of(d), Never {}),
        covariant,
    )
}

function in_fn_error(d: Derivation, ret: Ty, rule: root.engine.Rule) -> Derivation throws never {
    then(
        d,
        rule,
        Fn.new([], [], ret, left_of(d)),
        Fn.new([], [], ret, right_of(d)),
        covariant,
    )
}

function in_union_with(d: Derivation, extra: Ty, rule: root.engine.Rule) -> Derivation
    throws never
{
    let l = left_of(d);
    let r = right_of(d);
    let transfer = if (is_leaf(extra) && !overlaps(l, extra) && !overlaps(r, extra)) {
        absorbing
    } else {
        undecided
    };
    then(
        d,
        rule,
        Union.new([l, extra]),
        Union.new([r, extra]),
        transfer,
    )
}

function is_leaf(ty: Ty) -> bool throws never {
    ty is Prim
}

function base_of(lit: Lit) -> Ty throws never {
    match (lit.value) {
        int => Prim.int(),
        string => Prim.string(),
        bool => Prim.bool(),
    }
}

function overlaps(ty: Ty, leaf: Ty) -> bool throws never {
    match (ty) {
        let u: Union => { u.members().some((m) -> { overlaps(m, leaf) }) },
        let lit: Lit => base_of(lit) == leaf,
        Top | Alias => true,
        Prim | Never | EnumLit | Array | Map | Fn | Class | Enum | Iface | Var => { ty == leaf },
    }
}
