type Derived = root.engine.Rolled<root.algebra.Derivation>;

class Fact {
    name: string,
    generate: (root.engine.Seed) -> Derived throws never,
}

class Shape {
    name: string,
    first: Fact,
    rest: Fact[],

    function members(self) -> Fact[] throws never {
        [self.first].concat(self.rest)
    }
}

function alone(fact: Fact) -> Shape throws never {
    Shape {
        name: fact.name,
        first: fact,
        rest: [],
    }
}

function beside(name: string, one: Fact, other: Fact) -> Shape throws never {
    Shape {
        name,
        first: one,
        rest: [other],
    }
}

function leaves() -> root.algebra.Ty[] throws never {
    [
        root.algebra.Prim.int(),
        root.algebra.Prim.string(),
        root.algebra.Prim.bool(),
        root.algebra.Prim.float(),
        root.algebra.Prim.bigint(),
    ]
}

function pick_leaves(seed: root.engine.Seed, n: int) -> root.engine.Rolled<root.algebra.Ty[]>
    throws never
{
    root.engine.pick_distinct(seed, leaves(), n)
}

class LiteralPair {
    literal: root.algebra.Ty,
    concrete: root.algebra.Ty,
}

function literal_words() -> string[] throws never {
    ["sheep", "🐑"]
}

function pick_literal(seed: root.engine.Seed) -> root.engine.Rolled<LiteralPair> throws never {
    let n = root.engine.below(seed, 100);
    let words = literal_words();
    let pool = [
        LiteralPair {
            literal: root.algebra.Lit.new(n.value),
            concrete: root.algebra.Prim.int(),
        },
        LiteralPair {
            literal: root.algebra.Lit.new(words[n.value % words.length()]),
            concrete: root.algebra.Prim.string(),
        },
        LiteralPair {
            literal: root.algebra.Lit.new(n.value % 2 == 0),
            concrete: root.algebra.Prim.bool(),
        },
    ];
    let kind = root.engine.below(n.next, pool.length());
    root.engine.Rolled<LiteralPair> {
        value: pool[kind.value],
        next: kind.next,
    }
}

function pick_type_name(seed: root.engine.Seed, reserved: string[]) -> root.engine.Rolled<string>
    throws never
{
    let pool = type_names().filter((n) -> { !reserved.includes(n) });
    let picked = root.engine.pick_distinct(seed, pool, 1);
    root.engine.Rolled<string> {
        value: picked.value[0],
        next: picked.next,
    }
}

function box_decl(
    seed: root.engine.Seed,
    reserved: string[],
) -> root.engine.Rolled<root.algebra.ClassDecl> throws never {
    let n = pick_type_name(seed, reserved);
    root.engine.Rolled<root.algebra.ClassDecl> {
        value: root.algebra.ClassDecl {
            name: n.value,
            params: ["T"],
            fields: [
                root.algebra.FieldDecl {
                    name: "value",
                    ty: root.algebra.Var.new("T"),
                },
            ],
            impls: [],
        },
        next: n.next,
    }
}

function variant_names() -> string[] throws never {
    [
        "Left",
        "Right",
        "Up",
        "Down",
        "North",
        "South",
        "Red",
        "Green",
    ]
}

function pick_enum(seed: root.engine.Seed) -> root.engine.Rolled<root.algebra.EnumDecl>
    throws never
{
    let none: string[] = [];
    let n = pick_type_name(seed, none);
    let count = root.engine.below(n.next, 2);
    let variants = root.engine.pick_distinct(count.next, variant_names(), 2 + count.value);
    root.engine.Rolled<root.algebra.EnumDecl> {
        value: root.algebra.EnumDecl {
            name: n.value,
            variants: variants.value,
        },
        next: variants.next,
    }
}

function derived(d: root.algebra.Derivation, next: root.engine.Seed) -> Derived throws never {
    root.engine.Rolled<root.algebra.Derivation> {
        value: d,
        next: next,
    }
}

function never_bottom(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 1);
    derived(
        root.algebra.pair(
            root.algebra.Never {},
            l.value[0],
            root.algebra.Relation.Sub,
            never_bottom_rule(),
        ),
        l.next,
    )
}

function unknown_top(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 1);
    derived(
        root.algebra.pair(
            l.value[0],
            root.algebra.Top {},
            root.algebra.Relation.Sub,
            unknown_top_rule(),
        ),
        l.next,
    )
}

function identity(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 1);
    derived(
        root.algebra.pair(
            l.value[0],
            l.value[0],
            root.algebra.Relation.Equiv,
            identity_rule(),
        ),
        l.next,
    )
}

function union_member(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 2);
    derived(
        root.algebra.pair(
            l.value[0],
            root.algebra.Union.new(l.value),
            root.algebra.Relation.Sub,
            union_member_rule(),
        ),
        l.next,
    )
}

function union_subset(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 3);
    derived(
        root.algebra.pair(
            root.algebra.Union.new(l.value.slice(0, 2)),
            root.algebra.Union.new(l.value),
            root.algebra.Relation.Sub,
            union_subset_rule(),
        ),
        l.next,
    )
}

function literal_subtype(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_literal(seed);
    derived(
        root.algebra.pair(
            l.value.literal,
            l.value.concrete,
            root.algebra.Relation.Sub,
            literal_subtype_of_concrete(),
        ),
        l.next,
    )
}

function concrete_atomic(seed: root.engine.Seed) -> Derived throws never {
    let choice = root.engine.below(seed, 2);
    let l = if (choice.value == 0) {
        let order = root.engine.below(choice.next, 2);
        let tys: root.algebra.Ty[] = if (order.value == 0) {
            [root.algebra.Prim.int(), root.algebra.Prim.float()]
        } else {
            [root.algebra.Prim.float(), root.algebra.Prim.int()]
        };
        root.engine.Rolled<root.algebra.Ty[]> {
            value: tys,
            next: order.next,
        }
    } else {
        pick_leaves(choice.next, 2)
    };
    derived(
        root.algebra.pair(
            l.value[0],
            l.value[1],
            root.algebra.Relation.Unrelated,
            concrete_types_atomic(),
        ),
        l.next,
    )
}

function bool_true_false(seed: root.engine.Seed) -> Derived throws never {
    let order = root.engine.below(seed, 2);
    let members: root.algebra.Ty[] = if (order.value == 0) {
        [root.algebra.Lit.new(true), root.algebra.Lit.new(false)]
    } else {
        [root.algebra.Lit.new(false), root.algebra.Lit.new(true)]
    };
    derived(
        root.algebra.pair(
            root.algebra.Union.new(members),
            root.algebra.Prim.bool(),
            root.algebra.Relation.Equiv,
            bool_is_true_or_false(),
        ),
        order.next,
    )
}

function enum_variants(seed: root.engine.Seed) -> Derived throws never {
    let e = pick_enum(seed);
    let members = e.value.variants.map((v) -> {
        let ty: root.algebra.Ty = root.algebra.EnumLit.new(e.value, v);
        ty
    });
    derived(
        root.algebra.pair(
            root.algebra.Union.new(members),
            root.algebra.Enum.new(e.value),
            root.algebra.Relation.Equiv,
            enum_is_union_of_variants(),
        ),
        e.next,
    )
}

function literal_absorbed_fact(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_literal(seed);
    let order = root.engine.below(l.next, 2);
    let members = if (order.value == 0) {
        [l.value.literal, l.value.concrete]
    } else {
        [l.value.concrete, l.value.literal]
    };
    derived(
        root.algebra.pair(
            root.algebra.Union.new(members),
            l.value.concrete,
            root.algebra.Relation.Equiv,
            literal_absorbed(),
        ),
        order.next,
    )
}

function unknown_absorbs_fact(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 1);
    derived(
        root.algebra.pair(
            root.algebra.Union.new([l.value[0], root.algebra.Top {}]),
            root.algebra.Top {},
            root.algebra.Relation.Equiv,
            unknown_absorbs(),
        ),
        l.next,
    )
}

function never_omitted(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 1);
    derived(
        root.algebra.pair(
            root.algebra.Union.new([l.value[0], root.algebra.Never {}]),
            l.value[0],
            root.algebra.Relation.Equiv,
            never_omitted_from_unions(),
        ),
        l.next,
    )
}

function union_commutes(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 2);
    derived(
        root.algebra.pair(
            root.algebra.Union.new(l.value),
            root.algebra.Union.new(l.value.reverse()),
            root.algebra.Relation.Equiv,
            union_commutative(),
        ),
        l.next,
    )
}

function union_associates(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 3);
    derived(
        root.algebra.pair(
            root.algebra.Union.new([l.value[0], root.algebra.Union.new(l.value.slice(1, 3))]),
            root.algebra.Union.new(l.value),
            root.algebra.Relation.Equiv,
            union_associative(),
        ),
        l.next,
    )
}

function union_member_swapped(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 3);
    derived(
        root.algebra.pair(
            root.algebra.Union.new(l.value.slice(0, 2)),
            root.algebra.Union.new(l.value.slice(1, 3)),
            root.algebra.Relation.Unrelated,
            subset_based(),
        ),
        l.next,
    )
}

function union_regrouped_differs(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 4);
    derived(
        root.algebra.pair(
            root.algebra.Union.new([l.value[0], root.algebra.Union.new(l.value.slice(1, 3))]),
            root.algebra.Union.new([l.value[0], l.value[1], l.value[3]]),
            root.algebra.Relation.Unrelated,
            subset_based(),
        ),
        l.next,
    )
}

function foreign_literal_beside(seed: root.engine.Seed) -> Derived throws never {
    let lit = pick_literal(seed);
    let l = pick_leaves(lit.next, 2);
    let other = if (l.value[0] == lit.value.concrete) {
        l.value[1]
    } else {
        l.value[0]
    };
    let order = root.engine.below(l.next, 2);
    let members = if (order.value == 0) {
        [lit.value.literal, other]
    } else {
        [other, lit.value.literal]
    };
    derived(
        root.algebra.pair(
            other,
            root.algebra.Union.new(members),
            root.algebra.Relation.Sub,
            union_member_rule(),
        ),
        order.next,
    )
}

function unknown_beside_member(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 1);
    derived(
        root.algebra.pair(
            l.value[0],
            root.algebra.Union.new([l.value[0], root.algebra.Top {}]),
            root.algebra.Relation.Sub,
            union_member_rule(),
        ),
        l.next,
    )
}

function bool_beside_other_type(seed: root.engine.Seed) -> Derived throws never {
    let which = root.engine.below(seed, 2);
    let others = leaves().filter((leaf) -> { leaf != root.algebra.Prim.bool() });
    let other = root.engine.below(which.next, others.length());
    let order = root.engine.below(other.next, 2);
    let members = if (order.value == 0) {
        [root.algebra.Lit.new(which.value == 0), others[other.value]]
    } else {
        [others[other.value], root.algebra.Lit.new(which.value == 0)]
    };
    derived(
        root.algebra.pair(
            root.algebra.Union.new(members),
            root.algebra.Prim.bool(),
            root.algebra.Relation.Unrelated,
            subset_based(),
        ),
        order.next,
    )
}

function enum_variant_below_enum(seed: root.engine.Seed) -> Derived throws never {
    let e = pick_enum(seed);
    let pick = root.engine.below(e.next, e.value.variants.length());
    derived(
        root.algebra.pair(
            root.algebra.EnumLit.new(e.value, e.value.variants[pick.value]),
            root.algebra.Enum.new(e.value),
            root.algebra.Relation.Sub,
            literal_subtype_of_concrete(),
        ),
        pick.next,
    )
}

function variants_of_two_enums(seed: root.engine.Seed) -> Derived throws never {
    let first = pick_enum(seed);
    let name = pick_type_name(first.next, [first.value.name]);
    let variants = root.engine.pick_distinct(name.next, variant_names(), 2);
    let second = root.algebra.EnumDecl {
        name: name.value,
        variants: variants.value,
    };
    let order = root.engine.below(variants.next, 2);
    let own: root.algebra.Ty = root.algebra.EnumLit.new(first.value, first.value.variants[0]);
    let other: root.algebra.Ty = root.algebra.EnumLit.new(second, second.variants[0]);
    let members = if (order.value == 0) {
        [own, other]
    } else {
        [other, own]
    };
    derived(
        root.algebra.pair(
            root.algebra.Union.new(members),
            root.algebra.Enum.new(first.value),
            root.algebra.Relation.Unrelated,
            subset_based(),
        ),
        order.next,
    )
}

function literal_of_another_type(seed: root.engine.Seed) -> Derived throws never {
    let lit = pick_literal(seed);
    let l = pick_leaves(lit.next, 2);
    let other = if (l.value[0] == lit.value.concrete) {
        l.value[1]
    } else {
        l.value[0]
    };
    derived(
        root.algebra.pair(
            lit.value.literal,
            other,
            root.algebra.Relation.Unrelated,
            literal_subtype_of_concrete(),
        ),
        l.next,
    )
}

function never_beside_other(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 2);
    let order = root.engine.below(l.next, 2);
    let members: root.algebra.Ty[] = if (order.value == 0) {
        [l.value[0], root.algebra.Never {}]
    } else {
        [root.algebra.Never {}, l.value[0]]
    };
    derived(
        root.algebra.pair(
            root.algebra.Union.new(members),
            l.value[1],
            root.algebra.Relation.Unrelated,
            subset_based(),
        ),
        order.next,
    )
}

function alias_is_transparent(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 1);
    let none: string[] = [];
    let n = pick_type_name(l.next, none);
    let decl = root.algebra.AliasDecl {
        name: n.value,
        body: l.value[0],
    };
    derived(
        root.algebra.pair(
            root.algebra.Alias { decl: decl },
            l.value[0],
            root.algebra.Relation.Equiv,
            alias_transparent(),
        ),
        n.next,
    )
}

function list_alias(name: string, leaf: root.algebra.Ty) -> root.algebra.AliasDecl throws never {
    root.algebra.AliasDecl.recursive(name, (self) -> {
        root.algebra.Union.new([leaf, root.algebra.Array.new(self)])
    })
}

function equirecursive(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 1);
    let names = root.engine.pick_distinct(l.next, type_names(), 2);
    derived(
        root.algebra.pair(
            root.algebra.Alias {
                decl: list_alias(names.value[0], l.value[0]),
            },
            root.algebra.Alias {
                decl: list_alias(names.value[1], l.value[0]),
            },
            root.algebra.Relation.Equiv,
            equirecursive_identity(),
        ),
        names.next,
    )
}

function unfolds_once(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 1);
    let none: string[] = [];
    let n = pick_type_name(l.next, none);
    let decl = list_alias(n.value, l.value[0]);
    derived(
        root.algebra.pair(
            root.algebra.Alias { decl: decl },
            root.algebra.Union.new([
                l.value[0],
                root.algebra.Array.new(root.algebra.Alias { decl: decl }),
            ]),
            root.algebra.Relation.Equiv,
            partial_unfolding(),
        ),
        n.next,
    )
}

function unguarded_member_is_vacuous(seed: root.engine.Seed) -> Derived throws never {
    let names = root.engine.pick_distinct(seed, type_names(), 2);
    let with_member = root.algebra.AliasDecl.recursive(names.value[0], (self) -> {
        root.algebra.Union.new([self, root.algebra.Array.new(self)])
    });
    let plain = root.algebra.AliasDecl.recursive(names.value[1], (self) -> {
        root.algebra.Array.new(self)
    });
    derived(
        root.algebra.pair(
            root.algebra.Alias { decl: with_member },
            root.algebra.Alias { decl: plain },
            root.algebra.Relation.Equiv,
            unguarded_member_vacuous(),
        ),
        names.next,
    )
}

function alias_of_another_leaf(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 2);
    let none: string[] = [];
    let n = pick_type_name(l.next, none);
    let decl = root.algebra.AliasDecl {
        name: n.value,
        body: l.value[0],
    };
    derived(
        root.algebra.pair(
            root.algebra.Alias { decl: decl },
            l.value[1],
            root.algebra.Relation.Unrelated,
            subset_based(),
        ),
        n.next,
    )
}

function alias_below_union(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 2);
    let none: string[] = [];
    let n = pick_type_name(l.next, none);
    let decl = root.algebra.AliasDecl {
        name: n.value,
        body: l.value[0],
    };
    derived(
        root.algebra.pair(
            root.algebra.Alias { decl: decl },
            root.algebra.Union.new(l.value),
            root.algebra.Relation.Sub,
            union_member_rule(),
        ),
        n.next,
    )
}

function recursive_leaves_differ(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 2);
    let names = root.engine.pick_distinct(l.next, type_names(), 2);
    derived(
        root.algebra.pair(
            root.algebra.Alias {
                decl: list_alias(names.value[0], l.value[0]),
            },
            root.algebra.Alias {
                decl: list_alias(names.value[1], l.value[1]),
            },
            root.algebra.Relation.Unrelated,
            subset_based(),
        ),
        names.next,
    )
}

function unfolded_with_wrong_leaf(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 2);
    let none: string[] = [];
    let n = pick_type_name(l.next, none);
    let decl = list_alias(n.value, l.value[0]);
    derived(
        root.algebra.pair(
            root.algebra.Alias { decl: decl },
            root.algebra.Union.new([
                l.value[1],
                root.algebra.Array.new(root.algebra.Alias { decl: decl }),
            ]),
            root.algebra.Relation.Unrelated,
            subset_based(),
        ),
        n.next,
    )
}

function vacuous_beside_guarded(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 1);
    let names = root.engine.pick_distinct(l.next, type_names(), 2);
    let with_leaf = root.algebra.AliasDecl.recursive(names.value[0], (self) -> {
        root.algebra.Union.new([self, root.algebra.Array.new(l.value[0])])
    });
    let plain = root.algebra.AliasDecl.recursive(names.value[1], (self) -> {
        root.algebra.Array.new(self)
    });
    derived(
        root.algebra.pair(
            root.algebra.Alias { decl: with_leaf },
            root.algebra.Alias { decl: plain },
            root.algebra.Relation.Unrelated,
            subset_based(),
        ),
        names.next,
    )
}

function optional_superset(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 3);
    let names = root.engine.pick_distinct(l.next, binding_names(), 2);
    let required = root.algebra.Named.new(names.value[0], l.value[0], false);
    let more = root.algebra.Fn.new(
        [],
        [
            required,
            root.algebra.Named.new(names.value[1], l.value[1], true),
        ],
        l.value[2],
        root.algebra.Never {},
    );
    let fewer = root.algebra.Fn.new([], [required], l.value[2], root.algebra.Never {});
    derived(
        root.algebra.pair(
            more,
            fewer,
            root.algebra.Relation.Sub,
            fn_optional_superset(),
        ),
        names.next,
    )
}

function positional_count(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 2);
    let one = root.algebra.Fn.new([l.value[0]], [], l.value[1], root.algebra.Never {});
    let two = root.algebra.Fn.new(
        [l.value[0], l.value[0]],
        [],
        l.value[1],
        root.algebra.Never {},
    );
    derived(
        root.algebra.pair(
            one,
            two,
            root.algebra.Relation.Unrelated,
            fn_positional_count(),
        ),
        l.next,
    )
}

function same_positional_count(seed: root.engine.Seed) -> Derived throws never {
    let l = pick_leaves(seed, 2);
    let count = root.engine.below(l.next, 2);
    let params = if (count.value == 0) {
        [l.value[0]]
    } else {
        [l.value[0], l.value[0]]
    };
    let one = root.algebra.Fn.new(params, [], l.value[1], root.algebra.Never {});
    let other = root.algebra.Fn.new(params, [], l.value[1], root.algebra.Never {});
    derived(
        root.algebra.pair(
            one,
            other,
            root.algebra.Relation.Equiv,
            fn_positional_count(),
        ),
        count.next,
    )
}

function distinct_classes_same_shape(seed: root.engine.Seed) -> Derived throws never {
    let names = root.engine.pick_distinct(seed, type_names(), 2);
    let field = root.engine.pick_distinct(names.next, binding_names(), 1);
    let l = pick_leaves(field.next, 1);
    let shape = [
        root.algebra.FieldDecl {
            name: field.value[0],
            ty: l.value[0],
        },
    ];
    derived(
        root.algebra.pair(
            root.algebra.Class.new(
                root.algebra.ClassDecl {
                    name: names.value[0],
                    params: [],
                    fields: shape,
                    impls: [],
                },
                [],
            ),
            root.algebra.Class.new(
                root.algebra.ClassDecl {
                    name: names.value[1],
                    params: [],
                    fields: shape,
                    impls: [],
                },
                [],
            ),
            root.algebra.Relation.Unrelated,
            concrete_types_atomic(),
        ),
        l.next,
    )
}

function iface_decl(name: string) -> root.algebra.IfaceDecl throws never {
    root.algebra.IfaceDecl {
        name,
        params: [],
        assoc: [],
        bounds: [],
    }
}

function thing_decl(
    name: string,
    field: string,
    ty: root.algebra.Ty,
    impls: root.algebra.Impl[],
) -> root.algebra.ClassDecl throws never {
    root.algebra.ClassDecl {
        name,
        params: [],
        fields: [root.algebra.FieldDecl { name: field, ty }],
        impls,
    }
}

function typevar_is_itself(seed: root.engine.Seed) -> Derived throws never {
    let names = root.engine.pick_distinct(seed, type_names(), 1);
    let param = root.engine.pick_distinct(names.next, param_names(), 1);
    let variable = root.algebra.Var.bounded(
        param.value[0],
        root.algebra.Iface.of(iface_decl(names.value[0])),
    );
    derived(
        root.algebra.pair(
            variable,
            variable,
            root.algebra.Relation.Equiv,
            identity_rule(),
        ),
        param.next,
    )
}

function implementor_below_iface(seed: root.engine.Seed) -> Derived throws never {
    let names = root.engine.pick_distinct(seed, type_names(), 2);
    let field = root.engine.pick_distinct(names.next, binding_names(), 1);
    let l = pick_leaves(field.next, 1);
    let iface = iface_decl(names.value[0]);
    let cls = thing_decl(names.value[1], field.value[0], l.value[0], [
        root.algebra.Impl.of(iface),
    ]);
    derived(
        root.algebra.pair(
            root.algebra.Class.new(cls, []),
            root.algebra.Iface.of(iface),
            root.algebra.Relation.Sub,
            implementor_below_existential(),
        ),
        l.next,
    )
}

function requires_widens(seed: root.engine.Seed) -> Derived throws never {
    let names = root.engine.pick_distinct(seed, type_names(), 2);
    let base = iface_decl(names.value[0]);
    let extra = root.algebra.IfaceDecl {
        name: names.value[1],
        params: [],
        assoc: [],
        bounds: [root.algebra.Iface.of(base)],
    };
    derived(
        root.algebra.pair(
            root.algebra.Iface.of(extra),
            root.algebra.Iface.of(base),
            root.algebra.Relation.Sub,
            requires_widens_existential(),
        ),
        names.next,
    )
}

function typevar_below_its_bound(seed: root.engine.Seed) -> Derived throws never {
    let names = root.engine.pick_distinct(seed, type_names(), 1);
    let param = root.engine.pick_distinct(names.next, param_names(), 1);
    let iface = iface_decl(names.value[0]);
    derived(
        root.algebra.pair(
            root.algebra.Var.bounded(param.value[0], root.algebra.Iface.of(iface)),
            root.algebra.Iface.of(iface),
            root.algebra.Relation.Sub,
            typevar_below_bound(),
        ),
        param.next,
    )
}

function union_of_implementors(seed: root.engine.Seed) -> Derived throws never {
    let names = root.engine.pick_distinct(seed, type_names(), 3);
    let field = root.engine.pick_distinct(names.next, binding_names(), 1);
    let l = pick_leaves(field.next, 1);
    let iface = iface_decl(names.value[0]);
    let block = [root.algebra.Impl.of(iface)];
    let one = thing_decl(names.value[1], field.value[0], l.value[0], block);
    let two = thing_decl(names.value[2], field.value[0], l.value[0], block);
    derived(
        root.algebra.pair(
            root.algebra.Union.new([
                root.algebra.Class.new(one, []),
                root.algebra.Class.new(two, []),
            ]),
            root.algebra.Iface.of(iface),
            root.algebra.Relation.Sub,
            union_below_existential(),
        ),
        l.next,
    )
}

function non_implementor(seed: root.engine.Seed) -> Derived throws never {
    let names = root.engine.pick_distinct(seed, type_names(), 2);
    let field = root.engine.pick_distinct(names.next, binding_names(), 1);
    let l = pick_leaves(field.next, 1);
    let no_impls: root.algebra.Impl[] = [];
    let iface = iface_decl(names.value[0]);
    let cls = thing_decl(names.value[1], field.value[0], l.value[0], no_impls);
    derived(
        root.algebra.pair(
            root.algebra.Class.new(cls, []),
            root.algebra.Iface.of(iface),
            root.algebra.Relation.Unrelated,
            implements_is_nominal(),
        ),
        l.next,
    )
}

function same_class(seed: root.engine.Seed) -> Derived throws never {
    let names = root.engine.pick_distinct(seed, type_names(), 1);
    let field = root.engine.pick_distinct(names.next, binding_names(), 1);
    let l = pick_leaves(field.next, 1);
    let no_impls: root.algebra.Impl[] = [];
    let cls = thing_decl(names.value[0], field.value[0], l.value[0], no_impls);
    derived(
        root.algebra.pair(
            root.algebra.Class.new(cls, []),
            root.algebra.Class.new(cls, []),
            root.algebra.Relation.Equiv,
            identity_rule(),
        ),
        l.next,
    )
}

function implementor_beside_iface(seed: root.engine.Seed) -> Derived throws never {
    let names = root.engine.pick_distinct(seed, type_names(), 2);
    let field = root.engine.pick_distinct(names.next, binding_names(), 1);
    let l = pick_leaves(field.next, 1);
    let iface = iface_decl(names.value[0]);
    let cls = thing_decl(names.value[1], field.value[0], l.value[0], [
        root.algebra.Impl.of(iface),
    ]);
    let order = root.engine.below(l.next, 2);
    let thing: root.algebra.Ty = root.algebra.Class.new(cls, []);
    let base: root.algebra.Ty = root.algebra.Iface.of(iface);
    let members = if (order.value == 0) {
        [thing, base]
    } else {
        [base, thing]
    };
    derived(
        root.algebra.pair(
            root.algebra.Union.new(members),
            base,
            root.algebra.Relation.Equiv,
            implementor_below_existential(),
        ),
        order.next,
    )
}

function inner_names(d: root.algebra.Derivation) -> string[] throws never {
    root.algebra.decl_names_of([root.algebra.left_of(d), root.algebra.right_of(d)])
}

function strict_pair(seed: root.engine.Seed) -> Derived throws never {
    let pool: ((root.engine.Seed) -> Derived throws never)[] = [
        never_bottom,
        unknown_top,
        union_member,
        union_subset,
        literal_subtype,
        implementor_below_iface,
        requires_widens,
        typevar_below_its_bound,
        union_of_implementors,
    ];
    let choice = root.engine.below(seed, pool.length());
    pool[choice.value](choice.next)
}

function class_arg_invariant(seed: root.engine.Seed) -> Derived throws never {
    let inner = strict_pair(seed);
    let b = box_decl(inner.next, inner_names(inner.value));
    derived(
        root.algebra.in_class_arg(inner.value, b.value, generics_invariant()),
        b.next,
    )
}

function class_arg_of_equivalence(seed: root.engine.Seed) -> Derived throws never {
    let inner = equivalent_pair(seed);
    let b = box_decl(inner.next, inner_names(inner.value));
    derived(
        root.algebra.in_class_arg(inner.value, b.value, generics_invariant()),
        b.next,
    )
}

function array_invariant(seed: root.engine.Seed) -> Derived throws never {
    let inner = strict_pair(seed);
    derived(
        root.algebra.in_array(inner.value, generics_invariant()),
        inner.next,
    )
}

function array_of_equivalence(seed: root.engine.Seed) -> Derived throws never {
    let inner = equivalent_pair(seed);
    derived(
        root.algebra.in_array(inner.value, generics_invariant()),
        inner.next,
    )
}

function array_of_unknown(seed: root.engine.Seed) -> Derived throws never {
    let inner = unknown_top(seed);
    derived(
        root.algebra.in_array(inner.value, generics_invariant()),
        inner.next,
    )
}

function map_value_invariant(seed: root.engine.Seed) -> Derived throws never {
    let inner = strict_pair(seed);
    derived(
        root.algebra.in_map_value(inner.value, generics_invariant()),
        inner.next,
    )
}

function map_value_of_equivalence(seed: root.engine.Seed) -> Derived throws never {
    let inner = equivalent_pair(seed);
    derived(
        root.algebra.in_map_value(inner.value, generics_invariant()),
        inner.next,
    )
}

function param_contravariant(seed: root.engine.Seed) -> Derived throws never {
    let inner = strict_pair(seed);
    let r = pick_leaves(inner.next, 1);
    derived(
        root.algebra.in_fn_param(inner.value, r.value[0], fn_param_contravariant()),
        r.next,
    )
}

function return_covariant(seed: root.engine.Seed) -> Derived throws never {
    let inner = strict_pair(seed);
    derived(
        root.algebra.in_fn_return(inner.value, fn_return_covariant()),
        inner.next,
    )
}

function error_covariant(seed: root.engine.Seed) -> Derived throws never {
    let inner = strict_pair(seed);
    let r = pick_leaves(inner.next, 1);
    derived(
        root.algebra.in_fn_error(inner.value, r.value[0], fn_error_covariant()),
        r.next,
    )
}

function equivalent_pair(seed: root.engine.Seed) -> Derived throws never {
    let pool: ((root.engine.Seed) -> Derived throws never)[] = [
        identity,
        bool_true_false,
        enum_variants,
        literal_absorbed_fact,
        unknown_absorbs_fact,
        never_omitted,
        union_commutes,
        union_associates,
        alias_is_transparent,
        equirecursive,
        unfolds_once,
        unguarded_member_is_vacuous,
        typevar_is_itself,
    ];
    let choice = root.engine.below(seed, pool.length());
    pool[choice.value](choice.next)
}

function double_contravariance(seed: root.engine.Seed) -> Derived throws never {
    let inner = strict_pair(seed);
    let r = pick_leaves(inner.next, 1);
    let once = root.algebra.in_fn_param(inner.value, r.value[0], fn_param_contravariant());
    derived(
        root.algebra.in_fn_param(once, r.value[0], fn_param_contravariant()),
        r.next,
    )
}

function bottom_beside_member(seed: root.engine.Seed) -> Derived throws never {
    let inner = never_bottom(seed);
    let extra = pick_leaves(inner.next, 2);
    let other = if (extra.value[0] == root.algebra.right_of(inner.value)) {
        extra.value[1]
    } else {
        extra.value[0]
    };
    derived(
        root.algebra.in_union_with(inner.value, other, union_member_covariant()),
        extra.next,
    )
}

function carrying_wraps() -> ((root.algebra.Derivation, root.engine.Seed) -> Derived throws never)[]
    throws never
{
    [wrap_in_param, wrap_in_return, wrap_in_error]
}

function wrap_in_param(d: root.algebra.Derivation, seed: root.engine.Seed) -> Derived throws never {
    let r = pick_leaves(seed, 1);
    derived(
        root.algebra.in_fn_param(d, r.value[0], fn_param_contravariant()),
        r.next,
    )
}

function wrap_in_return(d: root.algebra.Derivation, seed: root.engine.Seed) -> Derived
    throws never
{
    derived(root.algebra.in_fn_return(d, fn_return_covariant()), seed)
}

function wrap_in_error(d: root.algebra.Derivation, seed: root.engine.Seed) -> Derived throws never {
    let r = pick_leaves(seed, 1);
    derived(
        root.algebra.in_fn_error(d, r.value[0], fn_error_covariant()),
        r.next,
    )
}

function carried(depth: int, seed: root.engine.Seed) -> Derived throws never {
    let inner = strict_pair(seed);
    let pool = carrying_wraps();
    baml.iter.Range.new(0, depth).reduce(
        (so_far, i) -> {
            let pick = root.engine.below(so_far.next, pool.length());
            pool[pick.value](so_far.value, pick.next)
        },
        inner,
    )
}

function carried_2(seed: root.engine.Seed) -> Derived throws never {
    carried(2, seed)
}

function carried_3(seed: root.engine.Seed) -> Derived throws never {
    carried(3, seed)
}

function carried_4(seed: root.engine.Seed) -> Derived throws never {
    carried(4, seed)
}

function fact(name: string, generate: (root.engine.Seed) -> Derived throws never) -> Fact
    throws never
{
    Fact {
        name: name,
        generate: generate,
    }
}

function shapes() -> Shape[] throws never {
    [
        alone(fact("never_bottom", never_bottom)),
        alone(fact("unknown_top", unknown_top)),
        alone(fact("union_member", union_member)),
        alone(fact("union_subset", union_subset)),
        alone(fact("literal_subtype", literal_subtype)),
        alone(fact("foreign_literal_beside", foreign_literal_beside)),
        alone(fact("unknown_beside_member", unknown_beside_member)),
        alone(fact("enum_variant_below_enum", enum_variant_below_enum)),
        alone(fact("alias_below_union", alias_below_union)),
        alone(fact("optional_superset", optional_superset)),
        alone(fact("implementor_below_iface", implementor_below_iface)),
        alone(fact("requires_widens", requires_widens)),
        alone(fact("typevar_below_its_bound", typevar_below_its_bound)),
        alone(fact("union_of_implementors", union_of_implementors)),
        alone(fact("param_contravariant", param_contravariant)),
        alone(fact("return_covariant", return_covariant)),
        alone(fact("error_covariant", error_covariant)),
        alone(fact("double_contravariance", double_contravariance)),
        alone(fact("carried_2", carried_2)),
        alone(fact("carried_3", carried_3)),
        alone(fact("carried_4", carried_4)),
        alone(fact("bottom_beside_member", bottom_beside_member)),
        beside(
            "union_reordered",
            fact("union_commutes", union_commutes),
            fact("union_member_swapped", union_member_swapped),
        ),
        beside(
            "union_regrouped",
            fact("union_associates", union_associates),
            fact("union_regrouped_differs", union_regrouped_differs),
        ),
        beside(
            "bool_as_literals",
            fact("bool_true_false", bool_true_false),
            fact("bool_beside_other_type", bool_beside_other_type),
        ),
        beside(
            "enum_as_variants",
            fact("enum_variants", enum_variants),
            fact("variants_of_two_enums", variants_of_two_enums),
        ),
        beside(
            "literal_beside_concrete",
            fact("literal_absorbed_fact", literal_absorbed_fact),
            fact("literal_of_another_type", literal_of_another_type),
        ),
        beside(
            "never_in_union",
            fact("never_omitted", never_omitted),
            fact("never_beside_other", never_beside_other),
        ),
        beside(
            "unknown_holds",
            fact("unknown_absorbs_fact", unknown_absorbs_fact),
            fact("array_of_unknown", array_of_unknown),
        ),
        beside(
            "two_leaves",
            fact("identity", identity),
            fact("concrete_atomic", concrete_atomic),
        ),
        beside(
            "alias_of_leaf",
            fact("alias_is_transparent", alias_is_transparent),
            fact("alias_of_another_leaf", alias_of_another_leaf),
        ),
        beside(
            "two_recursions",
            fact("equirecursive", equirecursive),
            fact("recursive_leaves_differ", recursive_leaves_differ),
        ),
        beside(
            "unfolding",
            fact("unfolds_once", unfolds_once),
            fact("unfolded_with_wrong_leaf", unfolded_with_wrong_leaf),
        ),
        beside(
            "unguarded_member",
            fact("unguarded_member_is_vacuous", unguarded_member_is_vacuous),
            fact("vacuous_beside_guarded", vacuous_beside_guarded),
        ),
        beside(
            "positional_arity",
            fact("same_positional_count", same_positional_count),
            fact("positional_count", positional_count),
        ),
        beside(
            "two_classes",
            fact("same_class", same_class),
            fact("distinct_classes_same_shape", distinct_classes_same_shape),
        ),
        beside(
            "class_and_interface",
            fact("implementor_beside_iface", implementor_beside_iface),
            fact("non_implementor", non_implementor),
        ),
        beside(
            "class_arg",
            fact("class_arg_of_equivalence", class_arg_of_equivalence),
            fact("class_arg_invariant", class_arg_invariant),
        ),
        beside(
            "array_element",
            fact("array_of_equivalence", array_of_equivalence),
            fact("array_invariant", array_invariant),
        ),
        beside(
            "map_value",
            fact("map_value_of_equivalence", map_value_of_equivalence),
            fact("map_value_invariant", map_value_invariant),
        ),
    ]
}

function facts() -> Fact[] throws never {
    shapes().flat_map((shape) -> { shape.members() })
}

function fact_helpers() -> string[] throws never {
    [
        "strict_pair",
        "equivalent_pair",
        "typevar_is_itself",
        "wrap_in_param",
        "wrap_in_return",
        "wrap_in_error",
    ]
}
