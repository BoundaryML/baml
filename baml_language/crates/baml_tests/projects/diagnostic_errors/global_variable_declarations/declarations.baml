// Global variables: the declaration shapes a file-scope `global` refuses.
//
// A global is ONE named binding, optionally annotated: `global NAME = value;`
// or `global NAME: Type = value;`. The shapes a body-level `own` admits beyond
// that have no meaning at file scope, and each is refused at its declaration.

// ── Clean: the two shapes a global takes ─────────────────────────────────────
global PLAIN = 1;
global ANNOTATED: string = "two";

// ── A destructure binds several names ────────────────────────────────────────
global [FIRST, SECOND] = [1, 2];

// ── `_` binds no name at all ─────────────────────────────────────────────────
global _ = 3;

// ── An alias chain binds two names ───────────────────────────────────────────
global ALIAS: own OTHER = 4;

// ── `global … else` has no body to leave ──────────────────────────────────────
global MAYBE: int = 5 else { 6 };

// ── `root` is the path to the package itself, so no global may take it ──────
global root = 7;

// ── A global shares the value namespace with functions, clients, and types ──
global Duplicated = 8;

function Duplicated() -> int {
    9
}

// ── The annotation is a declaration-level type ───────────────────────────────
global UNRESOLVED: NoSuchType = 10;
global HOLE: map<string, _> = { "eleven": 11 };

// ── The initializer is checked against the annotation ────────────────────────
global MISMATCHED: string = 12;
