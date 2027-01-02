// End-to-end runtime tests for BEP-typed-tags across Cranelift and Wasm:
// - Custom ClassTag / FieldTag / EnumTag / VariantTag classes (single & multi-position)
// - Named kwargs, defaulted kwargs, zero-arg bare `@Flag` and `@Flag()`
// - Constant arg expressions: null, bool, int, negative int, float, negative float,
//   string, interpolation-free backtick string, Enum.Variant, array, map
// - `docstring()` on Class, class.Field, Enum, enum.Value
// - `has_tag<T>()` (zero-allocation presence check)
// - `tag<T>()` returning a fresh locally-mutable instance per call
// - `tags()` preserving declaration order and upcasting to `reflect.Tag`
// - `reflect.Package.compile` Scion round-trip with local & imported tag classes

enum WireKind {
    Varint,
    LengthDelimited,
}

class TableTag {
    mut name: string,
    schema: string,

    implements reflect.Tag {}
    implements reflect.ClassTag {
        function build_tag(name: string = "", schema: string = "public") -> Self throws never {
            TableTag { name: name, schema: schema }
        }
    }
}

class ProtoField {
    mut number: int,
    wire: WireKind,
    packed: bool,
    scale: float,
    note: string?,
    mut labels: string[],
    mut opts: map<string, int>,

    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag(
            number: int = 0,
            wire: WireKind = WireKind.Varint,
            packed: bool = false,
            scale: float = 1.0,
            note: string? = null,
            labels: string[] = [],
            opts: map<string, int> = {},
        ) -> Self throws never {
            ProtoField {
                number: number,
                wire: wire,
                packed: packed,
                scale: scale,
                note: note,
                labels: labels.clone(),
                opts: opts.clone(),
            }
        }
    }
}

class Marker {
    implements reflect.Tag {}
    implements reflect.ClassTag {
        function build_tag() -> Self throws never {
            Marker {}
        }
    }
    implements reflect.FieldTag {
        function build_tag() -> Self throws never {
            Marker {}
        }
    }
    implements reflect.EnumTag {
        function build_tag() -> Self throws never {
            Marker {}
        }
    }
    implements reflect.VariantTag {
        function build_tag() -> Self throws never {
            Marker {}
        }
    }
}

class EnumMeta {
    prefix: string,

    implements reflect.Tag {}
    implements reflect.EnumTag {
        function build_tag(prefix: string = "") -> Self throws never {
            EnumMeta { prefix: prefix }
        }
    }
}

class VariantCode {
    code: int,
    label: string,

    implements reflect.Tag {}
    implements reflect.VariantTag {
        function build_tag(code: int = 0, label: string = "") -> Self throws never {
            VariantCode { code: code, label: label }
        }
    }
}

class UnusedFieldTag {
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag() -> Self throws never {
            UnusedFieldTag {}
        }
    }
}

/// A tagged user record.
@TableTag(name = "users", schema = "core")
@Marker
class TaggedUser {
    /// Primary key.
    @ProtoField(number = 1)
    @Marker
    id: int,
    /// Full name.
    @Marker()
    @ProtoField(
        wire = WireKind.LengthDelimited,
        number = 2,
        packed = true,
        scale = -2.5,
        note = `hello backtick`,
        labels = ["a", "b"],
        opts = { "min": -1, "max": 100 },
    )
    name: string,
    plain: string,
}

class PlainRecord {
    x: int,
}

/// Traffic light state.
@EnumMeta(prefix = "LIGHT_")
@Marker()
enum Light {
    /// Stop now.
    @VariantCode(code = -1, label = "stop")
    @Marker
    Red,
    /// Proceed.
    @Marker
    @VariantCode(code = 2)
    Green,
    Yellow,
}

enum PlainEnum {
    A,
}

test "class docstring, has_tag, tag, and tags preserve order" {
    own cls = reflect.Type.of<TaggedUser>().as_class();
    if (cls == null) {
        baml.sys.panic("expected class");
    }

    assert.equal(cls.docstring(), "A tagged user record.");
    assert.equal(cls.has_tag<TableTag>(), true);
    assert.equal(cls.has_tag<Marker>(), true);

    own tbl = cls.tag<TableTag>();
    if (tbl == null) {
        baml.sys.panic("expected TableTag");
    }
    assert.equal(tbl.name, "users");
    assert.equal(tbl.schema, "core");

    // Mutating the returned tag instance must not affect subsequent reads.
    tbl.name = "mutated";
    own tbl2 = cls.tag<TableTag>();
    if (tbl2 == null) {
        baml.sys.panic("expected second TableTag");
    }
    assert.equal(tbl2.name, "users");

    own all = cls.tags();
    assert.equal(all.length(), 2);
    own first_is_table = match (all[0]) {
        borrow x: TableTag => true,
        _ => false,
    };
    own second_is_marker = match (all[1]) {
        borrow x: Marker => true,
        _ => false,
    };
    assert.equal(first_is_table, true);
    assert.equal(second_is_marker, true);

    // Upcast ClassTag[] element to reflect.Tag.
    borrow base: reflect.Tag = all[0];
    own upcast_ok = match (base) {
        borrow t: TableTag => t.schema == "core",
        _ => false,
    };
    assert.equal(upcast_ok, true);

    // Plain class has null docstring and no tags.
    own plain = reflect.Type.of<PlainRecord>().as_class();
    if (plain == null) {
        baml.sys.panic("expected plain class");
    }
    assert.equal(plain.docstring(), null);
    assert.equal(plain.has_tag<TableTag>(), false);
    assert.equal(plain.tag<TableTag>(), null);
    assert.equal(plain.tags().length(), 0);
}

test "field docstring, has_tag, tag, defaults, complex const args, and fresh mutation" {
    own cls = reflect.Type.of<TaggedUser>().as_class();
    if (cls == null) {
        baml.sys.panic("expected class");
    }
    own fields = cls.fields();
    assert.equal(fields.length(), 3);

    // Field 0: id
    borrow f_id = fields[0];
    assert.equal(f_id.docstring(), "Primary key.");
    assert.equal(f_id.has_tag<ProtoField>(), true);
    assert.equal(f_id.has_tag<Marker>(), true);
    assert.equal(f_id.has_tag<UnusedFieldTag>(), false);
    assert.equal(f_id.tag<UnusedFieldTag>(), null);

    own pf0 = f_id.tag<ProtoField>();
    if (pf0 == null) {
        baml.sys.panic("expected ProtoField on id");
    }
    assert.equal(pf0.number, 1);
    assert.equal(pf0.wire == WireKind.Varint, true);
    assert.equal(pf0.packed, false);
    assert.equal(pf0.scale, 1.0);
    assert.equal(pf0.note, null);
    assert.equal(pf0.labels.length(), 0);
    assert.equal(pf0.opts.length(), 0);

    // Field 1: name
    borrow f_name = fields[1];
    assert.equal(f_name.docstring(), "Full name.");
    own pf1 = f_name.tag<ProtoField>();
    if (pf1 == null) {
        baml.sys.panic("expected ProtoField on name");
    }
    assert.equal(pf1.number, 2);
    assert.equal(pf1.wire == WireKind.LengthDelimited, true);
    assert.equal(pf1.packed, true);
    assert.equal(pf1.scale, -2.5);
    assert.equal(pf1.note, "hello backtick");
    assert.equal(pf1.labels.length(), 2);
    assert.equal(pf1.labels[0], "a");
    assert.equal(pf1.labels[1], "b");
    assert.equal(pf1.opts["min"], -1);
    assert.equal(pf1.opts["max"], 100);

    // Mutate nested array & map & scalar; next call returns fresh unmutated copy.
    pf1.number = 999;
    pf1.labels.push("c");
    pf1.opts["min"] = 42;
    own pf1_fresh = f_name.tag<ProtoField>();
    if (pf1_fresh == null) {
        baml.sys.panic("expected fresh ProtoField on name");
    }
    assert.equal(pf1_fresh.number, 2);
    assert.equal(pf1_fresh.labels.length(), 2);
    assert.equal(pf1_fresh.opts["min"], -1);

    // Declaration order on name: @Marker() then @ProtoField(...)
    own name_tags = f_name.tags();
    assert.equal(name_tags.length(), 2);
    own t0_marker = match (name_tags[0]) {
        borrow x: Marker => true,
        _ => false,
    };
    own t1_proto = match (name_tags[1]) {
        borrow x: ProtoField => true,
        _ => false,
    };
    assert.equal(t0_marker, true);
    assert.equal(t1_proto, true);

    // Field 2: plain
    borrow f_plain = fields[2];
    assert.equal(f_plain.docstring(), null);
    assert.equal(f_plain.has_tag<ProtoField>(), false);
    assert.equal(f_plain.tags().length(), 0);
}

test "enum and variant docstring, has_tag, tag, and tags" {
    own enm = reflect.Type.of<Light>().as_enum();
    if (enm == null) {
        baml.sys.panic("expected enum");
    }
    assert.equal(enm.docstring(), "Traffic light state.");
    assert.equal(enm.has_tag<EnumMeta>(), true);
    assert.equal(enm.has_tag<Marker>(), true);

    own em = enm.tag<EnumMeta>();
    if (em == null) {
        baml.sys.panic("expected EnumMeta");
    }
    assert.equal(em.prefix, "LIGHT_");
    assert.equal(enm.tags().length(), 2);

    own vals = enm.values();
    assert.equal(vals.length(), 3);

    // Red
    assert.equal(vals[0].docstring(), "Stop now.");
    assert.equal(vals[0].has_tag<VariantCode>(), true);
    assert.equal(vals[0].has_tag<Marker>(), true);
    own vc0 = vals[0].tag<VariantCode>();
    if (vc0 == null) {
        baml.sys.panic("expected VariantCode on Red");
    }
    assert.equal(vc0.code, -1);
    assert.equal(vc0.label, "stop");

    // Green: @Marker then @VariantCode(code = 2)
    assert.equal(vals[1].docstring(), "Proceed.");
    own gtags = vals[1].tags();
    assert.equal(gtags.length(), 2);
    own g0_marker = match (gtags[0]) {
        borrow x: Marker => true,
        _ => false,
    };
    assert.equal(g0_marker, true);
    own vc1 = vals[1].tag<VariantCode>();
    if (vc1 == null) {
        baml.sys.panic("expected VariantCode on Green");
    }
    assert.equal(vc1.code, 2);
    assert.equal(vc1.label, "");

    // Yellow: untagged
    assert.equal(vals[2].docstring(), null);
    assert.equal(vals[2].has_tag<VariantCode>(), false);
    assert.equal(vals[2].tag<VariantCode>(), null);
    assert.equal(vals[2].tags().length(), 0);

    // PlainEnum
    own plain = reflect.Type.of<PlainEnum>().as_enum();
    if (plain == null) {
        baml.sys.panic("expected PlainEnum");
    }
    assert.equal(plain.docstring(), null);
    assert.equal(plain.has_tag<EnumMeta>(), false);
    assert.equal(plain.tags().length(), 0);
}

test "scion reflect.Package.compile preserves typed tags" {
    own dyn_pkg = reflect.Package.compile(
        {
            "dyn.baml": `
/// Dynamically compiled tagged model.
@host.typed_tags.TableTag(name = "dyn_rows")
class DynRow {
    /// Dynamic key.
    @host.typed_tags.ProtoField(number = 7, packed = true)
    k: string,
}
`,
        },
        packages = { "host": reflect.Package.current() },
    );

    own cls = dyn_pkg.find_class("root.DynRow")?.as_type().as_class();
    if (cls == null) {
        baml.sys.panic("expected DynRow");
    }
    assert.equal(cls.docstring(), "Dynamically compiled tagged model.");
    assert.equal(cls.has_tag<TableTag>(), true);
    own tbl = cls.tag<TableTag>();
    if (tbl == null) {
        baml.sys.panic("expected TableTag on DynRow");
    }
    assert.equal(tbl.name, "dyn_rows");
    assert.equal(tbl.schema, "public");

    own fields = cls.fields();
    assert.equal(fields.length(), 1);
    assert.equal(fields[0].docstring(), "Dynamic key.");
    own pf = fields[0].tag<ProtoField>();
    if (pf == null) {
        baml.sys.panic("expected ProtoField on DynRow.k");
    }
    assert.equal(pf.number, 7);
    assert.equal(pf.packed, true);
}

class CachedTag {
    mut label: string,
    mut items: string[],
    implements baml.Clone {}
    implements reflect.Tag {}
    implements reflect.ClassTag {
        function build_tag() -> Self throws never {
            SHARED_CACHED_TAG.clone()
        }
    }
}

global SHARED_CACHED_TAG = CachedTag {
    label: "original",
    items: ["a"],
};

class NullableCollectionsTag {
    items: string[]?,
    meta: map<string, int>?,
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag(
            items: string[]? = null,
            meta: map<string, int>? = null,
        ) -> Self throws never {
            NullableCollectionsTag {
                items: if (items != null) { items.clone() } else { null },
                meta: if (meta != null) { meta.clone() } else { null },
            }
        }
    }
}

@CachedTag
class FreshnessAndNullableHost {
    @NullableCollectionsTag(items = ["x", "y"], meta = { "k": 7 })
    a: int,
    @NullableCollectionsTag(items = [], meta = {})
    b: int,
}

test "cached global tag returned from build_tag is deep-copied per read" {
    own cls = reflect.Type.of<FreshnessAndNullableHost>().as_class();
    if (cls == null) {
        baml.sys.panic("expected class");
    }
    own first = cls.tag<CachedTag>();
    if (first == null) {
        baml.sys.panic("expected CachedTag");
    }
    assert.equal(first.label, "original");
    assert.equal(first.items.length(), 1);
    first.label = "mutated";
    first.items.push("b");

    own second = cls.tag<CachedTag>();
    if (second == null) {
        baml.sys.panic("expected second CachedTag");
    }
    assert.equal(second.label, "original");
    assert.equal(second.items.length(), 1);
    assert.equal(second.items[0], "a");
}

test "nullable list and map tag args work with populated and empty literals" {
    own cls = reflect.Type.of<FreshnessAndNullableHost>().as_class();
    if (cls == null) {
        baml.sys.panic("expected class");
    }
    own fields = cls.fields();
    own t0 = fields[0].tag<NullableCollectionsTag>();
    if (t0 == null) {
        baml.sys.panic("expected NullableCollectionsTag on a");
    }
    borrow items0 = t0.items;
    borrow meta0 = t0.meta;
    if (items0 == null || meta0 == null) {
        baml.sys.panic("expected non-null collections on a");
    }
    assert.equal(items0.length(), 2);
    assert.equal(items0[0], "x");
    assert.equal(meta0["k"], 7);

    own t1 = fields[1].tag<NullableCollectionsTag>();
    if (t1 == null) {
        baml.sys.panic("expected NullableCollectionsTag on b");
    }
    borrow items1 = t1.items;
    borrow meta1 = t1.meta;
    if (items1 == null || meta1 == null) {
        baml.sys.panic("expected non-null empty collections on b");
    }
    assert.equal(items1.length(), 0);
    assert.equal(meta1.length(), 0);
}

// ============================================================================
// Complex const args, computed logic inside `build_tag`, self-tagged classes,
// and generic classes carrying tags
// ============================================================================

function _wire_label(kind: WireKind) -> string throws never {
    match (kind) {
        WireKind.Varint => "varint",
        WireKind.LengthDelimited => "bytes",
    }
}

class ComputedTag {
    summary: string,
    total: int,
    kinds: WireKind[],
    mut matrix: int[][],
    mut buckets: map<string, int[]>,

    implements reflect.Tag {}
    implements reflect.ClassTag {
        function build_tag(
            prefix: string = "default",
            kinds: WireKind[] = [],
            matrix: int[][] = [],
            buckets: map<string, int[]> = {},
        ) -> Self throws never {
            own total = 0;
            for (borrow row in matrix) {
                for (borrow n in row) {
                    total += n;
                }
            }
            for (own k in buckets.keys()) {
                for (borrow n in buckets[k]) {
                    total += n;
                }
            }
            own kind_names: string[] = [];
            own kinds_copy: WireKind[] = [];
            for (borrow k in kinds) {
                kind_names.push(_wire_label(k));
                kinds_copy.push(k);
            }
            ComputedTag {
                summary: `${prefix}:${kind_names.join(",")}:${total}`,
                total: total,
                kinds: kinds_copy,
                matrix: matrix.clone(),
                buckets: buckets.clone(),
            }
        }
    }
    implements reflect.FieldTag {
        function build_tag(
            prefix: string = "field",
            kinds: WireKind[] = [],
            matrix: int[][] = [],
            buckets: map<string, int[]> = {},
        ) -> Self throws never {
            own total = 0;
            for (borrow row in matrix) {
                for (borrow n in row) {
                    total += n;
                }
            }
            for (own k in buckets.keys()) {
                for (borrow n in buckets[k]) {
                    total += n;
                }
            }
            own kind_names: string[] = [];
            own kinds_copy: WireKind[] = [];
            for (borrow k in kinds) {
                kind_names.push(_wire_label(k));
                kinds_copy.push(k);
            }
            ComputedTag {
                summary: `${prefix}:${kind_names.join(",")}:${total}`,
                total: total,
                kinds: kinds_copy,
                matrix: matrix.clone(),
                buckets: buckets.clone(),
            }
        }
    }
}

/// A self-referential tag class that tags itself and its own field.
@SelfTag(label = "self_root")
class SelfTag {
    /// Self-tagged label.
    @SelfTag(label = "self_field")
    label: string,

    implements reflect.Tag {}
    implements reflect.ClassTag {
        function build_tag(label: string = "") -> Self throws never {
            SelfTag { label: label }
        }
    }
    implements reflect.FieldTag {
        function build_tag(label: string = "") -> Self throws never {
            SelfTag { label: label }
        }
    }
}

/// A generic container carrying class and field tags.
@TableTag(name = "boxes", schema = "generics")
@ComputedTag(
    prefix = "box_cls",
    kinds = [WireKind.LengthDelimited],
    matrix = [[5, -2]],
    buckets = { "k": [7, 3] },
)
class TaggedBox<T> {
    /// Generic payload.
    @ProtoField(number = 10, wire = WireKind.LengthDelimited)
    @Marker
    value: T,
    /// Computed field metadata.
    @ComputedTag(
        prefix = "box_note",
        kinds = [WireKind.Varint, WireKind.LengthDelimited],
        matrix = [[1, 2], [3, 4]],
        buckets = { "a": [10, 20], "b": [-5] },
    )
    note: string,
}

test "complex const args and computed build_tag logic" {
    own cls = reflect.Type.of<TaggedBox<int>>().as_class();
    if (cls == null) {
        baml.sys.panic("expected TaggedBox<int> class");
    }

    own ctag = cls.tag<ComputedTag>();
    if (ctag == null) {
        baml.sys.panic("expected ComputedTag on TaggedBox<int>");
    }
    assert.equal(ctag.total, 13);
    assert.equal(ctag.summary, "box_cls:bytes:13");
    assert.equal(ctag.kinds.length(), 1);
    assert.equal(ctag.kinds[0] == WireKind.LengthDelimited, true);
    assert.equal(ctag.matrix.length(), 1);
    assert.equal(ctag.matrix[0][0], 5);
    assert.equal(ctag.matrix[0][1], -2);
    assert.equal(ctag.buckets["k"].length(), 2);
    assert.equal(ctag.buckets["k"][1], 3);

    // Mutate nested containers returned by build_tag; next call must recompute cleanly.
    ctag.matrix[0].push(999);
    ctag.buckets["k"].push(888);
    own ctag2 = cls.tag<ComputedTag>();
    if (ctag2 == null) {
        baml.sys.panic("expected fresh ComputedTag");
    }
    assert.equal(ctag2.matrix[0].length(), 2);
    assert.equal(ctag2.buckets["k"].length(), 2);

    own fields = cls.fields();
    borrow note_field = fields[1];
    own ftag = note_field.tag<ComputedTag>();
    if (ftag == null) {
        baml.sys.panic("expected ComputedTag on note field");
    }
    // 1+2+3+4 + 10+20-5 = 35
    assert.equal(ftag.total, 35);
    assert.equal(ftag.summary, "box_note:varint,bytes:35");
    assert.equal(ftag.kinds.length(), 2);
    assert.equal(ftag.kinds[0] == WireKind.Varint, true);
    assert.equal(ftag.kinds[1] == WireKind.LengthDelimited, true);
    assert.equal(ftag.matrix.length(), 2);
    assert.equal(ftag.buckets["a"][0], 10);
    assert.equal(ftag.buckets["b"][0], -5);
}

test "generic classes preserve class tags, field tags, docstrings, and substituted field types" {
    own box_int = reflect.Type.of<TaggedBox<int>>().as_class();
    own box_str = reflect.Type.of<TaggedBox<string>>().as_class();
    if (box_int == null || box_str == null) {
        baml.sys.panic("expected generic class views");
    }

    assert.equal(box_int.docstring(), "A generic container carrying class and field tags.");
    assert.equal(box_str.docstring(), "A generic container carrying class and field tags.");

    assert.equal(box_int.has_tag<TableTag>(), true);
    assert.equal(box_str.has_tag<TableTag>(), true);
    assert.equal(box_int.has_tag<Marker>(), false);

    own tbl_i = box_int.tag<TableTag>();
    own tbl_s = box_str.tag<TableTag>();
    if (tbl_i == null || tbl_s == null) {
        baml.sys.panic("expected TableTag on both instantiations");
    }
    assert.equal(tbl_i.name, "boxes");
    assert.equal(tbl_i.schema, "generics");
    assert.equal(tbl_s.name, "boxes");
    assert.equal(tbl_s.schema, "generics");
    assert.equal(box_int.tags().length(), 2);
    assert.equal(box_str.tags().length(), 2);

    // Field types are substituted per instantiation while tags & docstrings stay intact.
    own int_fields = box_int.fields();
    own str_fields = box_str.fields();
    borrow f_int = int_fields[0];
    borrow f_str = str_fields[0];
    assert.equal(f_int.type == int.type(), true);
    assert.equal(f_str.type == string.type(), true);
    assert.equal(f_int.docstring(), "Generic payload.");
    assert.equal(f_str.docstring(), "Generic payload.");
    assert.equal(f_int.has_tag<ProtoField>(), true);
    assert.equal(f_int.has_tag<Marker>(), true);
    own pf_i = f_int.tag<ProtoField>();
    own pf_s = f_str.tag<ProtoField>();
    if (pf_i == null || pf_s == null) {
        baml.sys.panic("expected ProtoField on generic value field");
    }
    assert.equal(pf_i.number, 10);
    assert.equal(pf_i.wire == WireKind.LengthDelimited, true);
    assert.equal(pf_s.number, 10);

    // Narrow a generic class instance to reflect.AnyClass and read tags & field tags.
    own inst: reflect.AnyClass = TaggedBox<int> { value: 42, note: "hi" } else {
        baml.sys.panic("expected AnyClass");
    };
    assert.equal(inst.docstring(), "A generic container carrying class and field tags.");
    assert.equal(inst.has_tag<TableTag>(), true);
    own inst_tbl = inst.tag<TableTag>();
    if (inst_tbl == null) {
        baml.sys.panic("expected TableTag via AnyClass");
    }
    assert.equal(inst_tbl.name, "boxes");
    assert.equal(inst.tags().length(), 2);
    borrow inst_val_field = inst.find_field("value");
    if (inst_val_field == null) {
        baml.sys.panic("expected value field on AnyClass");
    }
    assert.equal(inst_val_field.value<int>(), 42);
    assert.equal(inst_val_field.has_tag<ProtoField>(), true);
    own inst_pf = inst_val_field.tag<ProtoField>();
    if (inst_pf == null) {
        baml.sys.panic("expected ProtoField via AnyClass field");
    }
    assert.equal(inst_pf.number, 10);
}

test "self-tagged class works without cycles" {
    own cls = reflect.Type.of<SelfTag>().as_class();
    if (cls == null) {
        baml.sys.panic("expected SelfTag class");
    }
    assert.equal(cls.docstring(), "A self-referential tag class that tags itself and its own field.");
    assert.equal(cls.has_tag<SelfTag>(), true);
    own root_tag = cls.tag<SelfTag>();
    if (root_tag == null) {
        baml.sys.panic("expected SelfTag on SelfTag");
    }
    assert.equal(root_tag.label, "self_root");

    own fields = cls.fields();
    borrow field = fields[0];
    assert.equal(field.docstring(), "Self-tagged label.");
    assert.equal(field.has_tag<SelfTag>(), true);
    own field_tag = field.tag<SelfTag>();
    if (field_tag == null) {
        baml.sys.panic("expected SelfTag on SelfTag.label");
    }
    assert.equal(field_tag.label, "self_field");
}

// ============================================================================
// End-to-end execution of `openai.internal.decisions` and `typesafeai.internal.jev`
// exercising `.tag<sap.Description>()`, `.tag<sap.Alias>()`, and `.has_tag<sap.Skip>()`
// ============================================================================

@sap.Description(text = "Which team should handle this ticket?")
enum DecisionTeam {
    @sap.Description(text = "Payments and refunds")
    Billing,
    @sap.Alias(name = "tech")
    @sap.Description(text = "Bugs and outages")
    Technical,
    Account,
    @sap.Skip
    Hidden,
}

class DecisionSentiment {
    @sap.Description(text = "Is the customer angry?")
    angry: bool,
    @sap.Description(text = "How likely is cancellation?")
    churn: float,
}

class DecisionReport {
    @sap.Alias(name = "department")
    route: DecisionTeam,
    @sap.Alias(name = "the customer")
    customer: DecisionSentiment,
    @sap.Skip
    notes: string?,
}

class DecisionJudged<T> {
    value: T,
    @sap.Description(text = "Is the judgment clear?")
    confident: bool,
}

class DecisionBadSkip {
    route: DecisionTeam,
    @sap.Skip
    required_secret: string,
}

test "openai.internal.decisions reads sap.Alias, sap.Description, and sap.Skip tags end-to-end" {
    // Enum options: alias -> key, description -> option description, skip -> omitted.
    own opts = openai.internal.decisions.options(reflect.Type.of<DecisionTeam>());
    assert.equal(opts.length(), 3);
    assert.equal(opts[0].key, "Billing");
    assert.equal(opts[0].description, "Payments and refunds");
    assert.equal(opts[1].key, "tech");
    assert.equal(opts[1].description, "Bugs and outages");
    assert.equal(opts[2].key, "Account");
    assert.equal(opts[2].description, null);

    // Enum literal union subset: skipped variant omitted, aliased variant keeps alias + description.
    own subset_opts = openai.internal.decisions.options(
        reflect.Type.of<DecisionTeam.Technical | DecisionTeam.Hidden | DecisionTeam.Account>(),
    );
    assert.equal(subset_opts.length(), 2);
    assert.equal(subset_opts[0].key, "tech");
    assert.equal(subset_opts[0].description, "Bugs and outages");
    assert.equal(subset_opts[1].key, "Account");

    // Class + nested class + skipped nullable field + enum @sap.Description fallback.
    own leaves = openai.internal.decisions.collect(
        reflect.Type.of<DecisionReport>(),
        [],
        [],
        null,
        false,
        [],
        [],
    );
    // `notes` is @sap.Skip so only 3 leaves: route, customer.angry, customer.churn.
    assert.equal(leaves.length(), 3);
    assert.equal(leaves[0].id, "route");
    assert.equal(leaves[0].instructions, "department: Which team should handle this ticket?");
    assert.equal(leaves[0].options.length(), 3);
    assert.equal(leaves[1].id, "customer.angry");
    assert.equal(leaves[1].instructions, "the customer.angry: Is the customer angry?");
    assert.equal(leaves[2].id, "customer.churn");
    assert.equal(leaves[2].instructions, "the customer.churn: How likely is cancellation?");

    // Assemble reconstructed class (skipped nullable field filled with null).
    own raw_assembled = openai.internal.decisions.assemble(
        reflect.Type.of<DecisionReport>(),
        [],
        {
            "route": DecisionTeam.Technical,
            "customer.angry": true,
            "customer.churn": 0.75,
        },
    );
    own report: DecisionReport = raw_assembled else {
        baml.sys.panic("expected DecisionReport");
    };
    assert.equal(report.route == DecisionTeam.Technical, true);
    assert.equal(report.customer.angry, true);
    assert.equal(report.customer.churn, 0.75);
    assert.equal(report.notes, null);

    // Generic class Judged<DecisionTeam>.
    own judged_leaves = openai.internal.decisions.collect(
        reflect.Type.of<DecisionJudged<DecisionTeam>>(),
        [],
        [],
        null,
        false,
        [],
        [],
    );
    assert.equal(judged_leaves.length(), 2);
    assert.equal(judged_leaves[0].id, "value");
    assert.equal(judged_leaves[0].instructions, "Which team should handle this ticket?");
    assert.equal(judged_leaves[1].id, "confident");
    assert.equal(judged_leaves[1].instructions, "Is the judgment clear?");

    // Non-nullable @sap.Skip field is rejected.
    own bad_rejected = {
        own _ = openai.internal.decisions.collect(
            reflect.Type.of<DecisionBadSkip>(),
            [],
            [],
            null,
            false,
            [],
            [],
        );
        false
    } catch_all (e) {
        borrow inv: ai.errors.InvalidRequest => inv.detail.includes("required_secret"),
        _ => false,
    };
    assert.equal(bad_rejected, true);
}

test "typesafeai.internal (JEV) reads sap.Alias, sap.Description, and sap.Skip tags end-to-end" {
    own opts = typesafeai.internal.options(reflect.Type.of<DecisionTeam>());
    assert.equal(opts.length(), 3);
    assert.equal(opts[0].key, "Billing");
    assert.equal(opts[0].description, "Payments and refunds");
    assert.equal(opts[1].key, "tech");
    assert.equal(opts[1].description, "Bugs and outages");
    assert.equal(opts[2].key, "Account");
    assert.equal(opts[2].description, null);

    own subset_opts = typesafeai.internal.options(
        reflect.Type.of<DecisionTeam.Technical | DecisionTeam.Hidden | DecisionTeam.Account>(),
    );
    assert.equal(subset_opts.length(), 2);
    assert.equal(subset_opts[0].key, "tech");
    assert.equal(subset_opts[1].key, "Account");

    own leaves = typesafeai.internal.collect(
        reflect.Type.of<DecisionReport>(),
        [],
        [],
        null,
        false,
        [],
        [],
    );
    assert.equal(leaves.length(), 3);
    assert.equal(leaves[0].id, "route");
    assert.equal(leaves[0].instructions, "department: Which team should handle this ticket?");
    assert.equal(leaves[1].id, "customer.angry");
    assert.equal(leaves[1].instructions, "the customer.angry: Is the customer angry?");
    assert.equal(leaves[2].id, "customer.churn");
    assert.equal(leaves[2].instructions, "the customer.churn: How likely is cancellation?");

    own raw_assembled = typesafeai.internal.assemble(
        reflect.Type.of<DecisionReport>(),
        [],
        {
            "route": DecisionTeam.Billing,
            "customer.angry": false,
            "customer.churn": 0.1,
        },
    );
    own report: DecisionReport = raw_assembled else {
        baml.sys.panic("expected DecisionReport");
    };
    assert.equal(report.route == DecisionTeam.Billing, true);
    assert.equal(report.customer.angry, false);
    assert.equal(report.customer.churn, 0.1);
    assert.equal(report.notes, null);

    own bad_rejected = {
        own _ = typesafeai.internal.collect(
            reflect.Type.of<DecisionBadSkip>(),
            [],
            [],
            null,
            false,
            [],
            [],
        );
        false
    } catch_all (e) {
        borrow inv: ai.errors.InvalidRequest => inv.detail.includes("required_secret"),
        _ => false,
    };
    assert.equal(bad_rejected, true);
}
