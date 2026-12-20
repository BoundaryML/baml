# The language

- **Conditions use truthiness.** `if`, `while`, match guards, `&&`, `||`, and `!` accept any value. Falsy values are `false`, `null`, numeric zero, empty strings, empty arrays/maps, and empty bytes; everything else is truthy. `&&` and `||` still return `bool`, not an operand value; they short-circuit. A truthy optional local narrows in the taken branch and on the right side of `&&` (`s && s.length() > 0`).
- **Locals.** `let` bindings are reassignable (`x = x + 1`), with no `mut` keyword (it's TS `let`, not Rust); inside a body `const` currently means the same as `let`, so use `let` for locals. An empty `{}` or `[]` takes its type from later use (`m.set("a", 1)`); annotate it (`let m: map<string, int> = {};`) when nothing pins it (E0155).
- **Global variables = top-level `const`.** `const MAX_RETRIES = 3;` / `const TAGS: string[] = ["a"];` at file scope (a top-level `let` is an error). Evaluated **once at startup**, in dependency order (forward references are fine; a cycle is E0181). Visible bare in its namespace; elsewhere `root.<ns>.NAME`. The binding is **immutable** (`X = …` is E0179), but its contents are shared by every call: `X.field = v` / `X.push(…)` mutate one engine-wide value. Initializers can't do io (read config with `env.NAME` at request time), `spawn`/`await`, or `return`; an uncaught throw stops startup (warning E0183; `catch` it). Locals/params shadow globals.
- **Classes.** Fields are `name: type,`; construct with `Type { field: val }`. Methods take a bare `self`; a function in a class without `self`, such as `function new(...) -> Self`, is static and is called as `Type.new(...)`. **Fields are mutable** (like TS): `obj.field = v` and `obj.field += n` work, and a `self` method can mutate in place (a side-effect method returns `void`). Struct-update spread is supported: `User { ...u, tier: Tier.Free }`. **Empty classes are legal** (`class Marker {}`), handy as union variants.
- **Interfaces = shared behavior + dynamic dispatch.** `interface I { function m(self) -> T throws never; }`; each method declares its `throws` clause. A method with a body is a default implementation, which an implementor may override. A class opts in via `implements I { … }` inside the class; a value typed `I` (or `I[]`) dispatches to the implementor at runtime. Interfaces can also declare associated types and generic bounds. `baml describe interfaces`.
- **Operators are interfaces, like Rust's traits.** `<`, `>`, and sorting need `baml.ops.Compare` (`cmp` returns a `baml.ops.Ordering`); `+`, `-`, `*`, `/`, and `%` call `baml.ops.Add<Rhs>`, `Subtract`, `Multiply`, `Divide`, and `Remainder`, each with a `type Output`; `==` compares structurally (deep, across classes/arrays/maps) unless the type implements `baml.ops.Equals`. `${}` uses `baml.ToString`, and json uses `baml.ToJson` / `baml.FromJson`. Implement them on your own classes to get the operator. `baml describe baml.ops`.
- **`requires`, not inheritance.** BAML has no inheritance: a class can't extend a class. `interface Pet requires Animal, Named { … }` makes those interfaces prerequisites of `Pet`. `Pet`'s default bodies can call their methods, and a value typed `Pet` exposes them. Every `Pet` implementor also writes its own `implements Animal` and `implements Named` blocks (E0125 otherwise). A diamond of `requires` compiles, and the shared interface is implemented once; a cycle is an error. When two interfaces on one class declare the same method name, an unqualified call is an error (E0121); call `obj.upcast<I>().m()` instead.
- **Pattern matching.** `match (v) { … }` over values/types; arms are `pattern => expr`: literals, `let x: T` (bind + narrow), class destructure `T { f: let y }`, or-patterns `A | B`, guards `… if cond`, `_`; must be exhaustive. Also `v is T` → bool (narrows), which takes any pattern (`k is Kind.A | Kind.B`), and `if let x: T = v { … } else { … }`. `baml describe patterns`.
- **Closures** `(x) -> { ... }` infer param/return from context (annotate `(x: T) -> R` only when ambiguous; the `->` is required).
- **Stdlib methods are snake_case, called on a value.** Some return new, some mutate in place, a few do both (`sort_by_key` sorts the receiver *and* returns it). To read the docs, run `baml describe <word/type/identifier/keyword/etc>`.
- **Arrays have a JS-like method set**: `map`/`filter`/`filter_map`/`reduce`/`find`/`some`/`every`/`flat_map`/`slice`/`concat`/`join`/`includes`/length(), plus in-place `push`/`pop`/`shift`/`unshift`/`sort_by`/`sort_by_key`. Most take closures that can `throws`. `.map`/`.filter` return arrays directly (no `.collect()`). `baml describe Array` gives more info.
- **Spread in list and map literals.** `[0, ...xs, 3]` builds a new list with the elements of `xs` copied in at that position, and `{ ...defaults, "type": 3 }` builds a new map with the entries of `defaults` copied in. A literal can hold several spreads in any position (`[...a, ...b]`, `{ ...a, "k": 1, ...b }`). The copy is shallow: the new container holds the same element and value references, so a class instance or nested list is shared with the operand. The operand is never changed, and the result is never an alias of it. Members are evaluated left to right, each operand once. In a map, a later member overrides an earlier one with an equal key; the key keeps the position where it first appeared, as with `m.set`. The operand of a list spread must have a list type and the operand of a map spread a map type, known at compile time (E0190 otherwise). A nullable container (`T[]?`), `unknown`, `baml.json.json`, any other union, and a class instance are rejected. Handle `null` first (`[...(xs ?? [])]`, `{ ...(m ?? {}) }`) or narrow with `match`. Because the result is a new container, an operand's elements only need to fit the result's element type: `let animals: Animal[] = [...dogs];` compiles although a `Dog[]` is not an `Animal[]`. In a `match` arm or an `if` body, `{` opens a block, so parenthesize a map literal there: `_ => ({ ...m, "k": 1 })`.
- **Tuples.** `let pair: (int, string) = (1, "a");` groups values with fixed, individually typed slots. Read with `pair.0` / `pair.1`, or destructure with `let (let n, let s) = pair;`. Slots cannot be reassigned. A one-element tuple needs a trailing comma: `(int,)` / `(1,)`.
- **Strings.** Backtick strings interpolate `${...}`; the old `#" "#` syntax is removed. Escape with `` \` `` / `\${`; nest with extra backticks.
- **Logging.** BAML has `log.info(..)`, `log.debug(..)`, `log.warn(..)`, and `log.error(..)`.
- **Reflection.** BAML has full reflection: `reflect.Type.of<T>()`, function signatures, `reflect.call_any`, and classes and enums built at runtime. `reflect.Package.current().globals()` maps each global (clients included) to its value; `get_global<T>(name)` / `find_global<T>(name)` read one by name. Explore it with `baml describe reflect`.

## Example: the language (methods, static constructors, interpolation, closures, maps, json, errors)

```baml
// BAML is a real language - no LLM here.
enum Tier {
    Free,
    Pro,
}

class User {
    name: string,
    tier: Tier,
    score: int,

    // static constructor (no self): called as `User.new(...)`
    function new(name: string, score: int) -> Self {
        User {
            name: name,
            tier: Tier.Pro,
            score: score,
        }
    }

    // method (bare self) + ${} interpolation (implicit .to_string() on the int)
    function label(self) -> string {
        `${self.name.to_upper_case()}:${self.score}`
    }

    // fields are MUTABLE like TS: assign / += on self in place; a side-effect method returns void
    function celebrate(self) -> void {
        self.score += 100;
    }
}

// inferred closures; sort_by_key; optional chaining + ?? over a possibly-null .at
function top_label(us: User[]) -> string {
    us.sort_by_key((u) -> { 0 - u.score }).at(0)?.label() ?? "none"
}

// map<string,int>: .get ?? default; explicit .to_string()
function tier_counts(us: User[]) -> map<string, int> {
    let counts: map<string, int> = {};
    for (let u in us) {
        counts.set(
            u.tier.to_string(),
            (counts.get(u.tier.to_string()) ?? 0) + 1,
        );
    }
    counts
}

// baml.json: decode<T>(text) and to<T>(j) read, stringify(v) and from(v) -> json write.
// Options by name: naming = baml.json.Naming.Aliased (use @alias names), indent = 2 or "\t",
// omit_nulls = true (leave out class fields holding null).
function roundtrip(u: User) -> User {
    baml.json.decode<User>(baml.json.stringify(u))
}

// `catch` with a typed arm handles ONE specific error and lets the rest propagate:
// a bad entry is skipped instead of failing the whole batch.
function parse_scores(texts: string[]) -> int[] {
    texts.filter_map((t) -> {
        baml.Int.parse(t) catch (e) {
            baml.errors.ParseError => null,
        }
    })
}

function truthy_label(s: string?) -> string {
    if (s) {
        "set"
    } else {
        "empty"
    }
}

test "lang" {
    let us = [User.new("ada", 90), User.new("bo", 30)];
    log.info(us);
    assert.equal(top_label(us), "ADA:90");
    assert.equal(tier_counts(us).get("Pro") ?? 0, 2);
    let kit = User.new("kit", 5);
    kit.celebrate(); // mutate in place
    kit.tier = Tier.Free; // direct field assignment
    assert.equal(kit.score, 105);
    let upgraded = User {
        ...kit,
        tier: Tier.Pro,
    };
    assert.is_type<User>(upgraded);
    assert.equal(upgraded.tier, Tier.Pro);
    assert.equal(285 / 100, 2);
    assert.equal(roundtrip(User.new("zoe", 7)).name, "zoe");
    assert.equal(parse_scores(["42", "x", "7"]), [42, 7]);
    assert.equal(truthy_label("value"), "set");
    assert.equal(truthy_label(""), "empty");
    assert.equal(truthy_label(null), "empty")
}
```

## Example: interfaces (shared behavior, default method, dynamic dispatch, `requires`)

```baml
interface Animal {
    function sound(self) -> string throws never;
    // default method
    function describe(self) -> string throws never {
        `${self.sound()}!`
    }
}

// Every Pet is an Animal, so Pet's defaults can call Animal's methods.
interface Pet requires Animal {
    function pet_name(self) -> string throws never;
    function greet(self) -> string throws never {
        `${self.pet_name()}: ${self.describe()}`
    }
}

class Dog {
    name: string,
    implements Animal {
        function sound(self) -> string {
            "woof"
        }
    }
    // needs `implements Animal` too
    implements Pet {
        function pet_name(self) -> string {
            self.name
        }
    }
}

class Cat {
    indoor: bool,
    implements Animal {
        function sound(self) -> string {
            "meow"
        }
        // override
        function describe(self) -> string {
            `quiet ${self.sound()}`
        }
    }
}

// an Animal[] holds any implementor; calls dispatch dynamically
function chorus(animals: Animal[]) -> string {
    animals.map((a) -> { a.describe() }).join(" ")
}

test "interfaces" {
    let animals: Animal[] = [Dog { name: "Rex" }, Cat { indoor: true }];
    assert.equal(chorus(animals), "woof! quiet meow");
    let pet: Pet = Dog { name: "Rex" };
    assert.equal(pet.greet(), "Rex: woof!");
    assert.equal(pet.sound(), "woof") // Animal's methods, through Pet
}
```

## Example: pattern matching (`match` over values + types, `is`, `if let`)

```baml
// One class per state; a union of them is matched exhaustively.
class Queued {}

class Retrying {
    attempt: int,
}

class Done {
    result: string,
}

type Job = Queued | Retrying | Done;

const MAX_ATTEMPTS = 3;

function status(job: Job) -> string {
    match (job) {
        Queued => "queued", // class pattern, no binding
        Done { result: "" } => "done, empty", // literal field
        let d: Done => `done: ${d.result}`, // typed binding (matches + narrows)
        Retrying { attempt: let n } if n >= MAX_ATTEMPTS => "giving up", // destructure + guard
        Retrying { attempt: let n } => `retry ${n}`,
    }
}

function classify(n: int) -> string {
    match (n) {
        0 => "zero",
        1 | 2 | 3 => "small", // or-pattern
        let x if x < 0 => "neg", // binding + guard
        _ => "big", // wildcard
    }
}

// `is` -> bool (and narrows)
function finished(jobs: Job[]) -> int {
    jobs.filter((j) -> { j is Done }).length()
}

// `if let PATTERN = expr { } else { }` binds and narrows in one step
function result_or_empty(job: Job) -> string {
    if let d: Done = job {
        d.result
    } else {
        ""
    }
}

test "patterns" {
    assert.equal(status(Queued {}), "queued");
    assert.equal(status(Done { result: "" }), "done, empty");
    assert.equal(status(Done { result: "ok" }), "done: ok");
    assert.equal(status(Retrying { attempt: 3 }), "giving up");
    assert.equal(status(Retrying { attempt: 1 }), "retry 1");
    assert.equal(classify(2), "small");
    assert.equal(classify(-5), "neg");
    assert.equal(
        finished([Queued {}, Done { result: "a" }, Done { result: "b" }]),
        2,
    );
    assert.equal(result_or_empty(Done { result: "ok" }), "ok");
    assert.equal(result_or_empty(Queued {}), "")
}
```
