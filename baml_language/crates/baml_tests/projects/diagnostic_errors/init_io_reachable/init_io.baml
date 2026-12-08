// E0163 — io reachable from `$init`.
//
// Global initializers are evaluated by the synthesized `$init`
// chainer when the engine is created, on a path that cannot suspend. An io
// sysop reached from one of those initializers therefore does not raise a
// catchable BAML error — it aborts engine construction with an opaque
// `InitFailed("$init yielded unexpectedly: SysOp BamlEnvGet")`. This project
// pins the check-time error that replaces that runtime death, and — just as
// importantly — the shapes that must stay CLEAN.

// ── Tainted: a direct env read in the declaration ────────────────────────────
// `baml.env.get_or_panic` is not itself a sysop; it calls `baml.env.get`,
// which is. The message names the sysop AND the first hop.
const DirectEnvRead = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = baml.env.get_or_panic("OPENAI_API_KEY"),
);

// ── Tainted: the sysop itself, with no intermediate hop ──────────────────────
// The other half of the message: with nothing between the declaration and the
// sysop there is no "through …" clause to print.
const RawSysop = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = baml.env.get("OPENAI_API_KEY") ?? "unset",
);

// ── Tainted: the read is one helper away (transitive) ────────────────────────
function load_secret() -> string {
    baml.env.get_or_panic("OPENAI_API_KEY")
}

const ViaHelper = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = load_secret(),
);

// ── Tainted: a network read, to show the rule is about io, not about env ─────
const ViaFetch = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = baml.http.fetch("https://vault.example/key").text(),
);

// ── Tainted: an IMMEDIATELY-INVOKED closure does run during `$init` ──────────
// The counterpart to `StoredThunk` below: putting the read in a lambda only
// helps when nothing calls the lambda. Here the call is right there.
const InvokedThunk = openai.ResponsesClient.new(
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

const ViaSpawn = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = spawned_secret(),
);

// ── CLEAN: `env.X` is a late-bound reference, not a read ─────────────────────
// `env.X` desugars to `baml.env.ref("X")`, which only constructs a
// `baml.env.Ref` holding the variable's NAME. Nothing is read until the
// credential is used at request time, so `$init` performs no io. If this ever
// starts erroring, the whole EnvRef feature is broken.
const LateBoundRef = openai.ResponsesClient.new(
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

const StoredThunk = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = pick_eager("literal-key", () -> { baml.env.get_or_panic("OPENAI_API_KEY") }),
);

// ── CLEAN: a plain literal, the baseline ─────────────────────────────────────
const LiteralKey = openai.ResponsesClient.new(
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

const LockedKey = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = InitKeyStore { key: "literal-key" }.read(),
);

// ── Tainted: a callback the callee calls runs during `$init` (BEP-91) ────────
// `map` calls the lambda it is handed, so the read inside runs now.
const FromMapCallback = ["HOME"].map((name) -> { baml.env.get_or_panic(name) });
const FromEmptyMap = [].map((name: string) -> { baml.env.get_or_panic(name) catch (e) { _ => "" } });

function read_reflected_key(name: string) -> string {
    baml.env.get_or_panic(name)
}

const InvalidReflectArguments = reflect.call_any(read_reflected_key, {}) catch (e) { _ => "" };
const ValidReflectArguments = reflect.call_any(read_reflected_key, { "name": "HOME" }) catch (e) { _ => "" };
const SpreadReflectArguments = reflect.call_any(read_reflected_key, { ...{ "name": "HOME" } }) catch (e) { _ => "" };

function read_reflected_budget(budget: float) -> string { baml.env.get_or_panic("HOME") }

const ExactReflectWidening = reflect.call_any(read_reflected_budget, { "budget": 150 }) catch (e) { _ => "" };
const LossyReflectWidening = reflect.call_any(read_reflected_budget, { "budget": 9007199254740993 }) catch (e) { _ => "" };

function read_noarg_reflected_key() -> string { baml.env.get_or_panic("HOME") }

function reflected_noarg(f: () -> string) -> string {
    reflect.call_any(f, {}) catch (e) { _ => "" }
}

function reflected_with_args(f: (string) -> string, args: map<string, unknown>) -> string {
    reflect.call_any(f, args) catch (e) { _ => "" }
}

function reflected_after_mutation(f: (string) -> string, args: map<string, unknown>) -> string {
    args.delete("name");
    reflect.call_any(f, args) catch (e) { _ => "" }
}

const ReflectedThroughHelper = reflected_with_args(read_reflected_key, { "name": "HOME" });
const InvalidThroughHelper = reflected_with_args(read_reflected_key, {});
const MutatedThroughHelper = reflected_after_mutation(read_reflected_key, { "name": "HOME" });
const ReflectedNoargThroughHelper = reflected_noarg(read_noarg_reflected_key);

const ReflectedInlineLambda = reflect.call_any(
    () -> { baml.env.get_or_panic("HOME") }, {},
) catch (e) { _ => "" };

const ReflectedLocalLambda = {
    let callback = (key: string) -> { baml.env.get_or_panic(key) };
    reflect.call_any(callback, { "key": "HOME" }) catch (e) { _ => "" }
};

const ReflectedInvalidLambda = reflect.call_any(
    (key: string) -> { baml.env.get_or_panic(key) }, {},
) catch (e) { _ => "" };

function blocked_reflection(f: (string) -> string) -> string {
    {
        reflect.call_any(f, {});
        reflect.call_any(f, { "name": "HOME" })
    } catch (e) { _ => "" }
}

function blocked_reflection_through_alias(f: (string) -> string) -> string {
    let alias = f;
    let copy = alias;
    {
        reflect.call_any(copy, {});
        reflect.call_any(f, { "name": "HOME" })
    } catch (e) { _ => "" }
}

function blocked_reflection_before_alias(f: (string) -> string) -> string {
    let alias = f;
    {
        reflect.call_any(f, {});
        reflect.call_any(alias, { "name": "HOME" })
    } catch (e) { _ => "" }
}

function reflect_through_local_arguments(f: (string) -> string) -> string {
    let alias = f;
    let args: map<string, unknown> = { "name": "HOME" };
    {
        reflect.call_any(alias, args);
        reflect.call_any(f, args)
    } catch (e) { _ => "" }
}

function blocked_by_local_arguments(f: (string) -> string) -> string {
    let alias = f;
    let args: map<string, unknown> = {};
    {
        reflect.call_any(alias, args);
        reflect.call_any(f, { "name": "HOME" })
    } catch (e) { _ => "" }
}

function reflected_after_local_mutation(f: (string) -> string) -> string {
    let args: map<string, unknown> = { "name": "HOME" };
    args.delete("name");
    reflect.call_any(f, args) catch (e) { _ => "" }
}

function handled_reflection(f: (string) -> string) -> string {
    let _ = reflect.call_any(f, {}) catch (e) { _ => "" };
    reflect.call_any(f, { "name": "HOME" }) catch (e) { _ => "" }
}

function reflected_wrapper_then_callback(f: (string) -> string) -> string {
    {
        reflect.call_any(() -> { f("HOME") }, {});
        reflect.call_any(f, { "name": "HOME" })
    } catch (e) { _ => "" }
}

function default_lambda_arena(callback: () -> int = () -> {
    let first = 1;
    let second = first + 2;
    let third = second + 3;
    let fourth = third + 4;
    fourth
}) -> int {
    let local = () -> { 1 };
    local()
}

const BlockedByReflectValidation = blocked_reflection(read_reflected_key);
const BlockedByAliasValidation = blocked_reflection_through_alias(read_reflected_key);
const AliasBlockedByValidation = blocked_reflection_before_alias(read_reflected_key);
const ReflectedWithLocalArguments = reflect_through_local_arguments(read_reflected_key);
const BlockedByLocalArguments = blocked_by_local_arguments(read_reflected_key);
const InvalidAfterLocalMutation = reflected_after_local_mutation(read_reflected_key);
const ReachedAfterHandledValidation = handled_reflection(read_reflected_key);
const ReflectedAfterWrapper = reflected_wrapper_then_callback(read_reflected_key);
const SeparateDefaultLambdaArena = default_lambda_arena();

interface ReflectiveRegistry {
    function invoke(
        self,
        f: (string) -> string throws unknown,
        args: map<string, unknown> = { "name": "HOME" },
    ) -> string throws never {
        reflect.call_any(f, args) catch (e) { _ => "" }
    }
}

class ReflectingRegistry {
    implements ReflectiveRegistry {
        function invoke(self, f: (string) -> string throws unknown, args: map<string, unknown> = { "name": "HOME" }) -> string throws never {
            reflect.call_any(f, args) catch (e) { _ => "" }
        }
    }
}

class ForwardingReflectiveRegistry {
    implements ReflectiveRegistry {
        function invoke(self, f: (string) -> string throws unknown, args: map<string, unknown> = { "name": "HOME" }) -> string throws never {
            ReflectiveRegistry.invoke(ReflectingRegistry {}, f, args = args)
        }
    }
}

function invoke_reflectively(registry: ReflectiveRegistry, f: (string) -> string, args: map<string, unknown>) -> string {
    registry.invoke(f, args = args)
}

const ReflectiveVirtualDirect = ReflectiveRegistry.invoke(ReflectingRegistry {}, read_reflected_key, args = { "name": "HOME" });
const ReflectiveVirtualDefault = ReflectiveRegistry.invoke(ReflectingRegistry {}, read_reflected_key);
const ReflectiveVirtualForwarded = invoke_reflectively(ForwardingReflectiveRegistry {}, read_reflected_key, { "name": "HOME" });
const ReflectiveVirtualInvalid = invoke_reflectively(ForwardingReflectiveRegistry {}, read_reflected_key, {});

// A user function that calls its callback is the same.
function apply_now(f: () -> string) -> string { f() }

const FromHelperCallback = apply_now(() -> { baml.env.get_or_panic("HOME") });

// ── Clean: a callback the callee only stores ─────────────────────────────────
function keep(f: () -> string throws never) -> () -> string throws never { f }

const KeptCallback = keep(() -> { baml.env.get_or_panic("HOME") catch (e) { _ => "" } });

// The selected implementation determines whether the callback runs.
interface CallbackRegistry {
    function add(self, f: () -> string throws never) -> int throws never
}

class StoringRegistry {
    implements CallbackRegistry {
        function add(self, f: () -> string throws never) -> int throws never { 0 }
    }
}

class CallingRegistry {
    implements CallbackRegistry {
        function add(self, f: () -> string throws never) -> int throws never {
            f().length()
        }
    }
}

class ConditionalRegistry {
    implements CallbackRegistry {
        function add(self, f: () -> string throws never) -> int throws never {
            if (false) { f().length() } else { 0 }
        }
    }
}

class ForwardingRegistry {
    implements CallbackRegistry {
        function add(self, f: () -> string throws never) -> int throws never {
            CallbackRegistry.add(CallingRegistry {}, f)
        }
    }
}

function register(r: CallbackRegistry, f: () -> string throws never) -> int throws never {
    r.add(f)
}

const RegisteredCallback = register(
    StoringRegistry {},
    () -> { baml.env.get_or_panic("HOME") catch (e) { _ => "" } },
);

const InvokedCallback = register(
    CallingRegistry {},
    () -> { baml.env.get_or_panic("HOME") catch (e) { _ => "" } },
);

const ConditionalVirtualCallback = register(
    ConditionalRegistry {},
    () -> { baml.env.get_or_panic("HOME") catch (e) { _ => "" } },
);

const ForwardedVirtualCallback = register(
    ForwardingRegistry {},
    () -> { baml.env.get_or_panic("HOME") catch (e) { _ => "" } },
);

// A conditional call and a factory that ignores its argument are both clean.
function maybe_apply(run: bool, f: () -> string throws never) -> string {
    if (run) { f() } else { "literal" }
}

function maybe_apply_after_guard(run: bool, f: () -> string throws never) -> string {
    if (!run) {
        return "literal";
    }
    f()
}

function make_safe(f: () -> string throws never) -> () -> string throws never {
    () -> { "literal" }
}

function use_factory(f: () -> string throws never) -> string {
    let key = make_safe(f);
    key()
}

const ConditionalCallback = maybe_apply(false, () -> { baml.env.get_or_panic("HOME") catch (e) { _ => "" } });
const GuardedCallback = maybe_apply_after_guard(false, () -> { baml.env.get_or_panic("HOME") catch (e) { _ => "" } });
const IgnoredCallback = use_factory(() -> { baml.env.get_or_panic("HOME") catch (e) { _ => "" } });

function identity_factory(f: () -> string throws never) -> () -> string throws never { f }

function alias_callback(f: () -> string throws never) -> string {
    let copy = f;
    let key = identity_factory(copy);
    key()
}

const AliasedCallback = alias_callback(() -> { baml.env.get_or_panic("HOME") catch (e) { _ => "" } });

// ── Tainted: a lambda called in place calls the callback it is handed ────────
function apply_inline(f: () -> string) -> string {
    ((g) -> { g() })(f)
}

const FromInlineLambda = apply_inline(() -> { baml.env.get_or_panic("HOME") });

function call_after_loop(f: () -> string throws never) -> string {
    for (let value in [1]) {
        break;
    }
    f()
}

const CalledAfterLoop = call_after_loop(() -> { baml.env.get_or_panic("HOME") catch (e) { _ => "" } });

function apply_inline_named(f: () -> string throws never) -> string {
    let safe = () -> { "literal" };
    ((run: () -> string throws never, store: () -> string throws never) -> string { run() })(store = f, run = safe)
}

const StoredInlineCallback = apply_inline_named(() -> { baml.env.get_or_panic("HOME") catch (e) { _ => "" } });
