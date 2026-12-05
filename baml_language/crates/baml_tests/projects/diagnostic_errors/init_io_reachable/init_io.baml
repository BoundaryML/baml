// E0158 — io reachable from `$init`.
//
// Top-level `client` declarations are evaluated by the synthesized `$init`
// chainer when the engine is created, on a path that cannot suspend. An io
// sysop reached from one of those initializers therefore does not raise a
// catchable BAML error — it aborts engine construction with an opaque
// `InitFailed("$init yielded unexpectedly: SysOp BamlEnvGet")`. This project
// pins the check-time error that replaces that runtime death, and — just as
// importantly — the shapes that must stay CLEAN.

// ── Tainted: a direct env read in the declaration ────────────────────────────
// `baml.env.get_or_panic` is not itself a sysop; it calls `baml.env.get`,
// which is. The message names the sysop AND the first hop.
client DirectEnvRead = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = baml.env.get_or_panic("OPENAI_API_KEY"),
);

// ── Tainted: the sysop itself, with no intermediate hop ──────────────────────
// The other half of the message: with nothing between the declaration and the
// sysop there is no "through …" clause to print.
client RawSysop = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = baml.env.get("OPENAI_API_KEY") ?? "unset",
);

// ── Tainted: the read is one helper away (transitive) ────────────────────────
function load_secret() -> string {
    baml.env.get_or_panic("OPENAI_API_KEY")
}

client ViaHelper = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = load_secret(),
);

// ── Tainted: a network read, to show the rule is about io, not about env ─────
client ViaFetch = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = baml.http.fetch("https://vault.example/key").text(),
);

// ── Tainted: an IMMEDIATELY-INVOKED closure does run during `$init` ──────────
// The counterpart to `StoredThunk` below: putting the read in a lambda only
// helps when nothing calls the lambda. Here the call is right there.
client InvokedThunk = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = (() -> { baml.env.get_or_panic("OPENAI_API_KEY") })(),
);

// ── Tainted: a `spawn { … }` body runs during `$init` too ────────────────────
// A spawn LOOKS like the stored thunk below — it lowers to a lambda — but it is
// a launch, not a value, and `$init` has no scheduler turn to launch onto, so
// io inside one is just as fatal as io written inline. The lambda-excluding
// walk has to re-seed the spawn body explicitly to see this.
function spawned_secret() -> string {
    await spawn { baml.env.get_or_panic("OPENAI_API_KEY") }
}

client ViaSpawn = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = spawned_secret(),
);

// ── CLEAN: `env.X` is a late-bound reference, not a read ─────────────────────
// `env.X` desugars to `baml.env.ref("X")`, which only constructs a
// `baml.env.Ref` holding the variable's NAME. Nothing is read until the
// credential is used at request time, so `$init` performs no io. If this ever
// starts erroring, the whole EnvRef feature is broken.
client LateBoundRef = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = env.OPENAI_API_KEY,
);

// ── CLEAN: a closure that reads env but is STORED, never invoked ─────────────
// `pick_eager` takes the thunk and drops it. Nothing runs the lambda during
// `$init`, so nothing performs io then. This is load-bearing: deferring an
// env read into a thunk the runner calls later is the pattern the feature
// exists to enable, and flagging it would make the analysis useless.
function pick_eager(
    eager: string,
    lazy: () -> string throws baml.errors.Io | baml.errors.ParseError,
) -> string {
    eager
}

client StoredThunk = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = pick_eager("literal-key", () -> { baml.env.get_or_panic("OPENAI_API_KEY") }),
);

// ── CLEAN: a plain literal, the baseline ─────────────────────────────────────
client LiteralKey = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "literal-key",
);

// ── CLEAN: taking a `baml.sync.atomic` lock ──────────────────────────────────
// `atomic` parks on a sys-op only when another task holds the lock, and
// `$init` runs with no other task alive, so the wait never runs there. A
// client whose construction locks something must stay allowed.
class InitKeyStore {
    key: string,

    function read(self) -> string {
        baml.sync.atomic(self, () -> string {
            self.key
        })
    }
}

client LockedKey = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = InitKeyStore { key: "literal-key" }.read(),
);

// ── Tainted: a callback the callee calls runs during `$init` (BEP-91) ────────
// `map` calls the lambda it is handed, so the read inside runs now.
const FromMapCallback = ["HOME"].map((name) -> { baml.env.get_or_panic(name) });

// A user function that calls its callback is the same.
function apply_now(f: () -> string) -> string { f() }

const FromHelperCallback = apply_now(() -> { baml.env.get_or_panic("HOME") });

// ── Clean: a callback the callee only stores ─────────────────────────────────
function keep(f: () -> string throws never) -> () -> string throws never { f }

const KeptCallback = keep(() -> { baml.env.get_or_panic("HOME") catch (e) { _ => "" } });

// A callback handed to an interface method, which may only store it: the
// implementation is not known here, so it does not count as called now.
interface CallbackRegistry {
    function add(self, f: () -> string throws never) -> int throws never
}

class StoringRegistry {
    implements CallbackRegistry {
        function add(self, f: () -> string throws never) -> int throws never { 0 }
    }
}

function register(r: CallbackRegistry, f: () -> string throws never) -> int throws never {
    r.add(f)
}

const RegisteredCallback = register(
    StoringRegistry {},
    () -> { baml.env.get_or_panic("HOME") catch (e) { _ => "" } },
);

// ── Tainted: a lambda called in place calls the callback it is handed ────────
function apply_inline(f: () -> string) -> string {
    ((g) -> { g() })(f)
}

const FromInlineLambda = apply_inline(() -> { baml.env.get_or_panic("HOME") });
