class SrTag {
    id: int,
    note: string,

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.id == other.id
        }
        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.id.hash(state)
        }
    }

    implements baml.FromJson {
        function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError {
            SrTag {
                id: baml.json.to<int>(j),
                note: "decoded",
            }
        }
    }
}

class SrNode {
    next: SrNode?,
    tag: SrTag,
}

function sr_chain(id: int, note: string) -> SrNode {
    SrNode {
        next: SrNode {
            next: null,
            tag: SrTag { id: id, note: note },
        },
        tag: SrTag { id: id, note: note },
    }
}

function sr_nested_overrides() -> bool {
    own a = sr_chain(1, "left");
    own b = sr_chain(1, "right");
    own c = sr_chain(2, "left");
    a.eq(b) && a == b && !a.eq(c) && a.eq(a)
}

function sr_cycle_rejected() -> void throws never {
    own _ = reflect.Package._compile(
        { "main.baml": `
            class SrNode {
                mut next: SrNode?,
            }
            function bad() -> SrNode {
                own node = SrNode { next: null };
                node.next = node;
                node
            }
        ` },
        {},
        {},
    ) catch (err) {
        reflect.errors.CompilationError => {
            assert.is_true(err.diagnostics.length() > 0);
            for (borrow d in err.diagnostics) {
                if (d.code == "E0206") {
                    return;
                }
            }
            baml.sys.panic("expected E0206 for cyclic SrNode")
        },
    };
    baml.sys.panic("expected cyclic SrNode to fail compilation")
}

test "synthesized_equals_keeps_cycles_and_nested_overrides" {
    assert.is_true(sr_nested_overrides());
    sr_cycle_rejected()
}

class SrNeverEqual {
    value: int,
    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            false
        }
        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.value.hash(state)
        }
    }
}

function sr_reflexive_operator() -> bool {
    own a = SrNeverEqual { value: 1 };
    a == a && !(a == SrNeverEqual { value: 1 })
}

test "same_reference_operator_precedes_explicit_override" {
    assert.is_true(sr_reflexive_operator());
    assert.is_true(!baml.ops.equals_equals(1, "1"))
}

class SrEnvelope<T> {
    item: T,
    items: T[],
    by_name: map<string, T>,
    optional: T?,
}

function sr_decode_nested() -> bool throws baml.json.DecodeError {
    own j: baml.json.json = {
        "item": 1,
        "items": [2],
        "by_name": { "x": 3 },
        "optional": null,
    };
    own a = SrEnvelope<SrTag>.from_json(j);
    own b = baml.json.to<SrEnvelope<SrTag>>(j);
    a.item.id == 1
        && a.item.note == "decoded"
        && a.items[0].id == 2
        && a.by_name["x"].id == 3
        && a.optional == null
        && a.eq(b)
}

test "synthesized_from_json_bypasses_only_root" {
    assert.is_true(sr_decode_nested())
}

function sr_callable_defaults<T>(value: T, other: T) -> bool
    throws baml.json.SerializationError | baml.json.DecodeError
{
    borrow render = value.to_string;
    borrow encode = value.to_json;
    own decode = T.from_json;
    borrow equal = value.eq;
    borrow unequal = value.neq;
    own restored = decode(encode());
    render() == restored.to_string() && equal(restored) && unequal(other)
}

test "structural_first_class_methods_keep_self_frames" {
    assert.is_true(sr_callable_defaults(
        SrEnvelope<int> {
            item: 1,
            items: [2],
            by_name: { "x": 3 },
            optional: null,
        },
        SrEnvelope<int> {
            item: 2,
            items: [2],
            by_name: { "x": 3 },
            optional: null,
        },
    ))
}
