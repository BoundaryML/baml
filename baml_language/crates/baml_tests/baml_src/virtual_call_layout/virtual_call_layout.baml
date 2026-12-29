// Calling interface methods through interface-typed values (`Terminator::VirtualCall`)
// with named/optional `CallLayout` arguments:
// - reordered keyword arguments
// - omitted optional default parameters (and explicit null vs omitted)
// - mixed positional + named + defaulted arguments (including UFCS `Iface.method(...)`)
// - interface default methods AND concrete class overrides (including reordered + extra optionals)
// - generic interfaces and generic interface methods with named/optional arguments
// - normal positional `VirtualCall` regression on the same interface

interface VclFormatter {
    function plain(self, value: string) -> string throws never {
        `plain:${value}`
    }

    function format(
        self,
        value: string,
        prefix: string = "[",
        suffix: string = "]",
    ) -> string throws never {
        `${prefix}${value}${suffix}`
    }

    function score(
        self,
        base: int,
        a: int = 1,
        b: int = 2,
        c: int = 3,
    ) -> int throws never {
        base * 1000 + a * 100 + b * 10 + c
    }

    function note_tag(
        self,
        value: string,
        note: string? = "default-note",
    ) -> string throws never {
        let rendered = if (note == null) { "explicit-null" } else { note };
        `${value}:${rendered}`
    }
}

// Adopts all interface default methods.
class VclDefaultFmt {
    implements VclFormatter {}
}

// Overrides with the same optional parameter order and custom defaults.
class VclOverrideSame {
    tag: string,

    implements VclFormatter {
        function plain(self, value: string) -> string throws never {
            `${self.tag}:${value}`
        }

        function format(
            self,
            value: string,
            prefix: string = "(",
            suffix: string = ")",
        ) -> string throws never {
            `${self.tag}:${prefix}${value}${suffix}`
        }

        function score(
            self,
            base: int,
            a: int = 4,
            b: int = 5,
            c: int = 6,
        ) -> int throws never {
            base * 1000 + a * 100 + b * 10 + c
        }

        function note_tag(
            self,
            value: string,
            note: string? = "same-note",
        ) -> string throws never {
            let rendered = if (note == null) { "same-null" } else { note };
            `${self.tag}:${value}:${rendered}`
        }
    }
}

// Overrides with reordered optional parameters AND an extra leading optional parameter.
class VclOverrideReordered {
    tag: string,

    implements VclFormatter {
        function plain(self, value: string) -> string throws never {
            `${self.tag}!${value}`
        }

        function format(
            self,
            value: string,
            extra: string = "!",
            suffix: string = "}",
            prefix: string = "{",
        ) -> string throws never {
            `${self.tag}:${prefix}${value}${extra}${suffix}`
        }

        function score(
            self,
            base: int,
            bonus: int = 7,
            c: int = 9,
            a: int = 7,
            b: int = 8,
        ) -> int throws never {
            bonus * 10000 + base * 1000 + a * 100 + b * 10 + c
        }

        function note_tag(
            self,
            value: string,
            extra: string = "+",
            note: string? = "reordered-note",
        ) -> string throws never {
            let rendered = if (note == null) { "reordered-null" } else { note };
            `${self.tag}:${value}${extra}${rendered}`
        }
    }
}

// Generic interface + generic method with optional/named arguments.
interface VclGenOp<A> {
    function plain_check<T>(self, a_val: unknown, t_val: unknown) -> string throws never {
        let a_ok = a_val is A;
        let t_ok = t_val is T;
        `${a_ok},${t_ok}`
    }

    function check<T>(
        self,
        a_val: unknown,
        t_val: unknown,
        prefix: string = "<",
        suffix: string = ">",
    ) -> string throws never {
        let a_ok = a_val is A;
        let t_ok = t_val is T;
        let self_unk: unknown = self.clone();
        let self_ok = self_unk is Self;
        `${prefix}${a_ok},${t_ok},${self_ok}${suffix}`
    }
}

class VclGenDefault<B> {
    item: B,

    implements VclGenOp<B> {}
}

class VclGenOverride<B> {
    label: string,
    item: B,

    implements VclGenOp<B> {
        function plain_check<T>(self, a_val: unknown, t_val: unknown) -> string throws never {
            let a_ok = a_val is B;
            let t_ok = t_val is T;
            `${self.label}:${a_ok},${t_ok}`
        }

        function check<T>(
            self,
            a_val: unknown,
            t_val: unknown,
            extra: string = "!",
            suffix: string = ")",
            prefix: string = "(",
        ) -> string throws never {
            let a_ok = a_val is B;
            let t_ok = t_val is T;
            `${self.label}:${prefix}${a_ok},${t_ok}${extra}${suffix}`
        }
    }
}

// Interface-typed helpers so MIR emits `Terminator::VirtualCall`.

function vcl_plain(f: VclFormatter, v: string) -> string throws never {
    f.plain(v)
}

function vcl_omitted(f: VclFormatter, v: string) -> string throws never {
    f.format(v)
}

function vcl_named_reordered(f: VclFormatter, v: string) -> string throws never {
    f.format(v, suffix = ">>", prefix = "<<")
}

function vcl_all_named_reordered(f: VclFormatter, v: string) -> string throws never {
    f.format(suffix = ">>", value = v, prefix = "<<")
}

function vcl_mixed_suffix_only(f: VclFormatter, v: string) -> string throws never {
    f.format(v, suffix = ">>")
}

function vcl_mixed_prefix_only(f: VclFormatter, v: string) -> string throws never {
    f.format(v, prefix = "<<")
}

function vcl_ufcs_named(f: VclFormatter, v: string) -> string throws never {
    VclFormatter.format(f, v, suffix = ">>")
}

function vcl_score_mixed(f: VclFormatter, base: int) -> int throws never {
    f.score(base, c = 2, a = 3)
}

function vcl_score_omitted(f: VclFormatter, base: int) -> int throws never {
    f.score(base)
}

function vcl_note_omitted(f: VclFormatter, v: string) -> string throws never {
    f.note_tag(v)
}

function vcl_note_explicit_null(f: VclFormatter, v: string) -> string throws never {
    f.note_tag(v, note = null)
}

function vcl_note_explicit_str(f: VclFormatter, v: string) -> string throws never {
    f.note_tag(v, note = "hi")
}

function vcl_gen_plain<A, T>(op: VclGenOp<A>, a_val: unknown, t_val: unknown) -> string throws never {
    op.plain_check<T>(a_val, t_val)
}

function vcl_gen_omitted<A, T>(op: VclGenOp<A>, a_val: unknown, t_val: unknown) -> string throws never {
    op.check<T>(a_val, t_val)
}

function vcl_gen_reordered<A, T>(op: VclGenOp<A>, a_val: unknown, t_val: unknown) -> string throws never {
    op.check<T>(a_val, t_val, suffix = "]]", prefix = "[[")
}

function vcl_gen_mixed<A, T>(op: VclGenOp<A>, a_val: unknown, t_val: unknown) -> string throws never {
    op.check<T>(a_val, t_val, suffix = "]]")
}

test "positional_virtual_call_regression" {
    let d = VclDefaultFmt {};
    let s = VclOverrideSame { tag: "S" };
    let r = VclOverrideReordered { tag: "R" };
    assert.equal(vcl_plain(d, "Ada"), "plain:Ada");
    assert.equal(vcl_plain(s, "Ada"), "S:Ada");
    assert.equal(vcl_plain(r, "Ada"), "R!Ada")
}

test "virtual_call_omitted_optional_defaults" {
    let d = VclDefaultFmt {};
    let s = VclOverrideSame { tag: "S" };
    let r = VclOverrideReordered { tag: "R" };
    assert.equal(vcl_omitted(d, "Ada"), "[Ada]");
    assert.equal(vcl_omitted(s, "Ada"), "S:(Ada)");
    assert.equal(vcl_omitted(r, "Ada"), "R:{Ada!}");
    assert.equal(vcl_score_omitted(d, 2), 2123);
    assert.equal(vcl_score_omitted(s, 2), 2456);
    assert.equal(vcl_score_omitted(r, 2), 72789)
}

test "virtual_call_named_reordered_arguments" {
    let d = VclDefaultFmt {};
    let s = VclOverrideSame { tag: "S" };
    let r = VclOverrideReordered { tag: "R" };
    assert.equal(vcl_named_reordered(d, "Ada"), "<<Ada>>");
    assert.equal(vcl_named_reordered(s, "Ada"), "S:<<Ada>>");
    assert.equal(vcl_named_reordered(r, "Ada"), "R:<<Ada!>>");
    assert.equal(vcl_all_named_reordered(d, "Ada"), "<<Ada>>");
    assert.equal(vcl_all_named_reordered(s, "Ada"), "S:<<Ada>>");
    assert.equal(vcl_all_named_reordered(r, "Ada"), "R:<<Ada!>>")
}

test "virtual_call_mixed_positional_named_and_defaulted" {
    let d = VclDefaultFmt {};
    let s = VclOverrideSame { tag: "S" };
    let r = VclOverrideReordered { tag: "R" };
    assert.equal(vcl_mixed_suffix_only(d, "Ada"), "[Ada>>");
    assert.equal(vcl_mixed_suffix_only(s, "Ada"), "S:(Ada>>");
    assert.equal(vcl_mixed_suffix_only(r, "Ada"), "R:{Ada!>>");
    assert.equal(vcl_mixed_prefix_only(d, "Ada"), "<<Ada]");
    assert.equal(vcl_mixed_prefix_only(s, "Ada"), "S:<<Ada)");
    assert.equal(vcl_mixed_prefix_only(r, "Ada"), "R:<<Ada!}");
    assert.equal(vcl_ufcs_named(d, "Ada"), "[Ada>>");
    assert.equal(vcl_ufcs_named(s, "Ada"), "S:(Ada>>");
    assert.equal(vcl_ufcs_named(r, "Ada"), "R:{Ada!>>");
    assert.equal(vcl_score_mixed(d, 1), 1322);
    assert.equal(vcl_score_mixed(s, 1), 1352);
    assert.equal(vcl_score_mixed(r, 1), 71382)
}

test "virtual_call_omitted_default_vs_explicit_null" {
    let d = VclDefaultFmt {};
    let s = VclOverrideSame { tag: "S" };
    let r = VclOverrideReordered { tag: "R" };
    assert.equal(vcl_note_omitted(d, "x"), "x:default-note");
    assert.equal(vcl_note_omitted(s, "x"), "S:x:same-note");
    assert.equal(vcl_note_omitted(r, "x"), "R:x+reordered-note");
    assert.equal(vcl_note_explicit_null(d, "x"), "x:explicit-null");
    assert.equal(vcl_note_explicit_null(s, "x"), "S:x:same-null");
    assert.equal(vcl_note_explicit_null(r, "x"), "R:x+reordered-null");
    assert.equal(vcl_note_explicit_str(d, "x"), "x:hi");
    assert.equal(vcl_note_explicit_str(s, "x"), "S:x:hi");
    assert.equal(vcl_note_explicit_str(r, "x"), "R:x+hi")
}

test "generic_interface_and_method_virtual_call_with_named_and_optional_args" {
    let gd = VclGenDefault<int> { item: 1 };
    let go = VclGenOverride<int> { label: "G", item: 2 };
    assert.equal(vcl_gen_plain<int, string>(gd, 42, "ok"), "true,true");
    assert.equal(vcl_gen_plain<int, string>(go, 42, 99), "G:true,false");
    assert.equal(vcl_gen_omitted<int, string>(gd, 42, "ok"), "<true,true,true>");
    assert.equal(vcl_gen_omitted<int, string>(go, 42, 99), "G:(true,false!)");
    assert.equal(vcl_gen_reordered<int, string>(gd, 42, "ok"), "[[true,true,true]]");
    assert.equal(vcl_gen_reordered<int, string>(go, "bad", "ok"), "G:[[false,true!]]");
    assert.equal(vcl_gen_mixed<int, string>(gd, 42, 99), "<true,false,true]]");
    assert.equal(vcl_gen_mixed<int, string>(go, 42, "ok"), "G:(true,true!]]")
}
