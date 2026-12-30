// A catch arm's binding covers every error its test admits
//
// The arm \`Tag\` takes any thrown \`Tag\`: a declared class that implements it,
// and whatever else turns out to, from an \`Other\` or a callback's effect. The
// binding is a \`Tag\`, not only the class.
interface Tag {
    function label(self) -> string throws never
}

interface Other {
    function other(self) -> int throws never
}

class A {
    only_a: string
    implements Tag {
        function label(self) -> string throws never { "a" }
    }
}

function risky(own: bool, o: Other) -> string throws A | Other {
    if (own) {
        throw A { only_a: "x" }
    }
    throw o
}

function interface_fact(o: Other) -> string throws Other {
    risky(false, o) catch (e) {
        Tag => {
            let t = e;
             // ^ user.Tag
            t.label()
        }
    }
}

function callback_effect(cb: () -> string, own: bool) -> string {
    {
        if (own) {
            throw A { only_a: "x" }
        }
        cb()
    } catch (e) {
        Tag => {
            let t = e;
             // ^ user.Tag
            t.label()
        }
    }
}
