# Style rules

ALWAYS follow these rules, in new code and in edits. Each entry shows a bad form and a good form. **Gap** marks a workaround for something BAML doesn't have yet.

Entries 12, 14, 17, 18, and 22 add structure. Apply them where the structure removes duplication or encodes an invariant the program relies on, not to one-off code.

## 1. Name repeated values

Repeated literals drift apart, and readers can't tell which ones are the same.

Bad:

```baml
function page(xs: string[]) -> string[] {
    xs.slice(0, 25)
}

function is_full(xs: string[]) -> bool {
    xs.length() >= 25
}
```

Good:

```baml
const PAGE_SIZE = 25;

function page(xs: string[]) -> string[] {
    xs.slice(0, PAGE_SIZE)
}

function is_full(xs: string[]) -> bool {
    xs.length() >= PAGE_SIZE
}
```

## 2. Throw instead of returning error fields

Callers can ignore an `error` field. They can't ignore `throws`.

Bad:

```baml
class Result {
    value: string?,
    error: string?,
}

function lookup(domain: string) -> Result {
    if (!domain.includes(".")) {
        return Result {
            value: null,
            error: "bad domain",
        };
    }
    Result {
        value: domain,
        error: null,
    }
}
```

Good:

```baml
function lookup(domain: string) -> string throws baml.errors.InvalidArgument {
    if (!domain.includes(".")) {
        throw baml.errors.InvalidArgument {
            message: "bad domain",
        };
    }
    domain
}
```

## 3. Prefer a functional style, especially on containers

Transform arrays with `filter`, `map`, and friends instead of looping and mutating
an accumulator. Each step says what it does, and there's no state to track.

Bad:

```baml
class User {
    name: string,
    active: bool,
}

function active_names(users: User[]) -> string[] {
    let out: string[] = [];
    for (let u in users) {
        if (u.active) {
            out.push(u.name);
        }
    }
    out
}
```

Good:

```baml
class User {
    name: string,
    active: bool,
}

function active_names(users: User[]) -> string[] {
    users.filter((u) -> { u.active }).map((u) -> { u.name })
}
```

## 4. Use `match` instead of `if` chains

`match` is exhaustive, so a new variant is a compile error instead of a silent fallthrough.

Bad:

```baml
enum Color {
    Red,
    Green,
}

function hex(c: Color) -> string {
    if (c == Color.Red) {
        "#f00"
    } else {
        "#0f0"
    }
}
```

Good:

```baml
enum Color {
    Red,
    Green,
}

function hex(c: Color) -> string {
    match (c) {
        Color.Red => "#f00",
        Color.Green => "#0f0",
    }
}
```

## 5. Use truthiness

`null`, `false`, `0`, and empty strings and collections are falsy.

Bad:

```baml
function greet(name: string?) -> string {
    if (name != null && name.length() > 0) {
        return `hi ${name}`;
    }
    "hi"
}
```

Good:

```baml
function greet(name: string?) -> string {
    if (name) {
        return `hi ${name}`;
    }
    "hi"
}
```

## 6. Use template strings instead of `+`

Bad:

```baml
function greet(name: string) -> string {
    "hi " + name + "!"
}
```

Good:

```baml
function greet(name: string) -> string {
    `hi ${name}!`
}
```

## 7. Prefer the standard library to handwritten code

The stdlib is tested, and readers already know what it does. A local helper has to be read
to be trusted.

Bad:

```baml
function has_prefix(s: string, prefix: string) -> bool {
    s.length() >= prefix.length() && s.slice(0, prefix.length()) == prefix
}

function is_secure(url: string) -> bool {
    has_prefix(url, "https://")
}
```

Good:

```baml
function is_secure(url: string) -> bool {
    url.starts_with("https://")
}
```

## 8. Say what a regex matches

At minimum, a comment with what it matches and an example. For long regexes, verbose mode
(`(?x)`) lets you split it up and comment each part.

Bad:

```baml
function is_ticket_id(text: string) -> bool {
    baml.regex.new(`^[A-Z]{2,5}-\\d+$`).has_match(text)
}
```

Good:

```baml
function is_ticket_id(text: string) -> bool {
    // A ticket ID like "BAML-1024": 2 to 5 capital letters, a dash, then digits.
    baml.regex.new(`^[A-Z]{2,5}-\\d+$`).has_match(text)
}
```

## 9. Use a class instead of a joined string

Bad:

```baml
function contact_key(name: string, email: string) -> string {
    `${name}|${email}`
}
```

Good:

```baml
class ContactKey {
    name: string,
    email: string,
}
```

## 10. Use a closed type for fixed sets of values

`string` accepts typos. Use an enum or a literal union.

Bad:

```baml
class Ticket {
    status: string,
}

function is_open(t: Ticket) -> bool {
    t.status == "open"
}
```

Good:

```baml
enum Status {
    Open,
    Closed,
}

class Ticket {
    status: Status,
}

function is_open(t: Ticket) -> bool {
    t.status == Status.Open
}
```

## 11. Use literal unions for raw values, enums for concepts

Use a literal union when the strings themselves are the data: wire formats, protocol values,
or a small option on one function. Use an enum for a concept that shows up across the
codebase, or that needs methods or interfaces. Both work with `match`.

Bad:

```baml
enum Method {
    Get,
    Post,
}

function request_line(method: Method, path: string) -> string {
    let verb = match (method) {
        Method.Get => "GET",
        Method.Post => "POST",
    };
    `${verb} ${path}`
}
```

Good:

```baml
function request_line(method: "GET" | "POST", path: string) -> string {
    `${method} ${path}`
}
```

## 12. Throw error classes with data, not strings

Callers can match on a class and read its fields. Put the data that explains the failure in
fields, and build the message in `to_string` instead of storing it.

Bad:

```baml
function load(users: map<string, string>, id: string) -> string {
    users.get(id) ?? throw `no user with id ${id}`
}
```

Good:

```baml
class UserNotFound {
    id: string,

    implements baml.ToString {
        function to_string(self) -> string {
            `no user with id ${self.id}`
        }
    }
}

function load(users: map<string, string>, id: string) -> string throws UserNotFound {
    users.get(id) ?? throw UserNotFound { id: id }
}
```

## 13. Use time methods instead of nanoseconds

Bad:

```baml
function elapsed_ms(start: baml.time.Instant) -> bigint {
    (baml.time.Instant.now().to_timestamp_nanoseconds() - start.to_timestamp_nanoseconds())
        / 1000000n
}
```

Good:

```baml
function elapsed_ms(start: baml.time.Instant) -> bigint {
    start.elapsed().to_milliseconds()
}
```

## 14. Validate in a constructor

Check once, then pass the validated type around.

Bad:

```baml
function record(score: float) -> string {
    if (score < 0.0 || score > 1.0) {
        return "invalid";
    }
    `recorded ${score}`
}
```

Good:

```baml
class Score {
    value: float,

    function new(value: float) -> Self throws baml.errors.InvalidArgument {
        if (value < 0.0 || value > 1.0) {
            throw baml.errors.InvalidArgument {
                message: "score out of range",
            };
        }
        Score { value: value }
    }
}

function record(score: Score) -> string {
    `recorded ${score.value}`
}
```

## 15. Throw instead of returning sentinel values

`-1`, `""`, and `null` meaning "failed" look like real values, so callers forget to check.

Bad:

```baml
function parse_port(text: string) -> int {
    int.parse(text) catch (e) {
        _ => -1,
    }
}
```

Good:

```baml
function parse_port(text: string) -> int throws baml.errors.ParseError {
    int.parse(text)
}
```

## 16. Catch where you can recover

Don't let one bad item fail the whole batch.

Bad:

```baml
class NotFound {
    id: string,
}

function lookup(id: string) -> string throws NotFound {
    if (!id) {
        throw NotFound { id: id };
    }
    id
}

function lookup_all(ids: string[]) -> string[] throws NotFound {
    ids.map((id) -> { lookup(id) })
}
```

Good:

```baml
class NotFound {
    id: string,
}

function lookup(id: string) -> string throws NotFound {
    if (!id) {
        throw NotFound { id: id };
    }
    id
}

function lookup_all(ids: string[]) -> string[] {
    ids.filter_map((id) -> {
        lookup(id) catch (e) {
            NotFound => null,
        }
    })
}
```

## 17. Put functions in classes

Most functions belong to a class: the one whose data they work on. Keep free functions for
small utilities shared across classes. Functions that take the same arguments are a sign
of a missing class.

Bad:

```baml
function save(dir: string, name: string, body: string) -> void throws baml.errors.Io {
    baml.fs.write(`${dir}/${name}`, body);
}

function load(dir: string, name: string) -> string throws baml.errors.Io | baml.errors.ParseError {
    baml.fs.read(`${dir}/${name}`)
}
```

Good:

```baml
class Store {
    dir: string,

    function path(self, name: string) -> string {
        `${self.dir}/${name}`
    }

    function save(self, name: string, body: string) -> void throws baml.errors.Io {
        baml.fs.write(self.path(name), body);
    }

    function load(self, name: string) -> string throws baml.errors.Io | baml.errors.ParseError {
        baml.fs.read(self.path(name))
    }
}
```

## 18. Implement builtin interfaces instead of ad-hoc methods

Implement `ToString`, `Compare`, `ToJson`, `FromJson`, and the others instead of inventing
method names. Then `<`, `${}` interpolation, and `sort` work on your type like they do on
builtins. Write the `implements` block inside the class, next to the data it uses.

Bad:

```baml
class Version {
    major: int,
    minor: int,

    function label(self) -> string {
        `${self.major}.${self.minor}`
    }

    function older_than(self, other: Version) -> bool {
        self.major < other.major || (self.major == other.major && self.minor < other.minor)
    }
}
```

Good:

```baml
class Version {
    major: int,
    minor: int,

    implements baml.ToString {
        function to_string(self) -> string {
            `${self.major}.${self.minor}`
        }
    }

    implements baml.ops.Compare {
        function cmp(self, other: Self) -> baml.ops.Ordering {
            if (self.major != other.major) {
                self.major.cmp(other.major)
            } else {
                self.minor.cmp(other.minor)
            }
        }
    }
}
```

## 19. Pin `throws` on your public API

The errors a function throws are part of its contract, like its return type. If `throws` is
inferred, a change deep in the call tree can add a new error that reaches your users with no
change to the signature. Pin it on functions other packages or the generated SDK call, so
that change is a compile error instead. Leave it inferred on internal helpers.

Pin explicit types, never `throws unknown`: it accepts every later change, which is what
pinning is there to prevent (rule 30).

Bad:

```baml
function parse_age(text: string) -> int {
    int.parse(text)
}
```

Good:

```baml
function parse_age(text: string) -> int throws baml.errors.ParseError {
    int.parse(text)
}
```

## 20. Model states as a union, not optional fields

Optional fields that are "only set when..." allow combinations that make no sense, like a
job with both a result and an error. One class per state makes them unrepresentable.

Bad:

```baml
class Job {
    result: string?,
    error: string?,
}

function describe(job: Job) -> string {
    let result = job.result;
    let error = job.error;
    if (error) {
        `failed: ${error}`
    } else if (result) {
        `done: ${result}`
    } else {
        "running"
    }
}
```

Good:

```baml
class Running {}

class Done {
    result: string,
}

class Failed {
    error: string,
}

type Job = Running | Done | Failed;

function describe(job: Job) -> string {
    match (job) {
        Running => "running",
        let d: Done => `done: ${d.result}`,
        let f: Failed => `failed: ${f.error}`,
    }
}
```

## 21. Use one generic function instead of copies that differ by output type

Bad:

```baml
const Fast = openai.ResponsesClient.new(model = "gpt-5.6-luna");

class Summary {
    text: string,
}

class Outline {
    points: string[],
}

function ExtractSummary(notes: string) -> Summary {
    client: Fast
    prompt: `Read these notes: ${notes}`
}

function ExtractOutline(notes: string) -> Outline {
    client: Fast
    prompt: `Read these notes: ${notes}`
}
```

Good:

```baml
const Fast = openai.ResponsesClient.new(model = "gpt-5.6-luna");

function Extract<Output>(notes: string) -> Output {
    client: Fast
    prompt: `Read these notes: ${notes}`
}
```

## 22. Put per-type behavior in an interface, not a `match`

When several classes each compute something their own way, give each class a method through
a shared interface. Each class's logic stays with the class, and a new class is one new
implementation instead of a new arm in every `match`.

Bad:

```baml
class Square {
    side: float,
}

class Rect {
    width: float,
    height: float,
}

function area(shape: Square | Rect) -> float {
    match (shape) {
        let s: Square => s.side * s.side,
        let r: Rect => r.width * r.height,
    }
}
```

Good:

```baml
interface Shape {
    function area(self) -> float throws never;
}

class Square {
    side: float,

    implements Shape {
        function area(self) -> float {
            self.side * self.side
        }
    }
}

class Rect {
    width: float,
    height: float,

    implements Shape {
        function area(self) -> float {
            self.width * self.height
        }
    }
}
```

## 23. Exit early instead of nesting

`?? throw` and `?? return` handle the missing case on one line, and the rest of the function
stays flat.

Bad:

```baml
class UserNotFound {
    id: string,
}

class BadEmail {
    email: string,
}

function email_domain(emails: map<string, string>, id: string) -> string
    throws UserNotFound | BadEmail
{
    let email = emails.get(id);
    if (email) {
        let domain = email.split("@").at(1);
        if (domain) {
            domain
        } else {
            throw BadEmail { email: email };
        }
    } else {
        throw UserNotFound { id: id };
    }
}
```

Good:

```baml
class UserNotFound {
    id: string,
}

class BadEmail {
    email: string,
}

function email_domain(emails: map<string, string>, id: string) -> string
    throws UserNotFound | BadEmail
{
    let email = emails.get(id) ?? throw UserNotFound { id: id };
    email.split("@").at(1) ?? throw BadEmail { email: email }
}
```

## 24. Catch the errors you can handle, not everything

`_` also catches failures you didn't plan for. Name the errors you can recover from and let
the rest propagate. Where a `_` arm is needed, record or rethrow the error in it; don't return
a default.

Bad:

```baml
const DEFAULT_SETTINGS = "{}";

function load_settings(path: string) -> string {
    baml.fs.read(path) catch (e) {
        _ => DEFAULT_SETTINGS,
    }
}
```

Good:

```baml
const DEFAULT_SETTINGS = "{}";

function load_settings(path: string) -> string throws baml.errors.ParseError {
    baml.fs.read(path) catch (e) {
        baml.errors.Io => DEFAULT_SETTINGS,
    }
}
```

## 25. End with the result; use `return` only to exit early

Bad:

```baml
function label(n: int) -> string {
    if (n < 0) {
        return "negative";
    }
    return `${n}`;
}
```

Good:

```baml
function label(n: int) -> string {
    if (n < 0) {
        return "negative";
    }
    `${n}`
}
```

## 26. Write multi-line strings as indented backtick literals

The compiler strips the common indentation and the leading and trailing blank lines, so the
string reads the way it prints.

Bad:

```baml
function usage() -> string {
    "usage: tool [options]\n  -h  show help\n  -v  verbose"
}
```

Good:

```baml
function usage() -> string {
    `
        usage: tool [options]
          -h  show help
          -v  verbose
    `
}
```

## 27. Throw on invalid input instead of substituting a default

A placeholder like `"untitled"` hides the bug and spreads bad data.

Bad:

```baml
class Tag {
    name: string,

    function new(name: string) -> Self {
        if (!name) {
            return Tag { name: "untitled" };
        }
        Tag { name: name }
    }
}
```

Good:

```baml
class Tag {
    name: string,

    function new(name: string) -> Self throws baml.errors.InvalidArgument {
        if (!name) {
            throw baml.errors.InvalidArgument {
                message: "tag name is empty",
            };
        }
        Tag { name: name }
    }
}
```

## 28. Use `is` with an or-pattern instead of `==` chains

`is` takes any pattern, so one test covers several values. The subject is written and read once.

Bad:

```baml
enum UserKind {
    Admin,
    Moderator,
    Helper,
    Member,
}

class User {
    name: string,
    kind: UserKind,
}

function is_staff(user: User) -> bool {
    user.kind == UserKind.Admin || user.kind == UserKind.Moderator || user.kind == UserKind.Helper
}
```

Good:

```baml
enum UserKind {
    Admin,
    Moderator,
    Helper,
    Member,
}

class User {
    name: string,
    kind: UserKind,
}

function is_staff(user: User) -> bool {
    user.kind is UserKind.Admin | UserKind.Moderator | UserKind.Helper
}
```

## 29. Don't write functions that only forward their arguments

A function whose body is one call with the same arguments adds a name to learn and nothing else. Call the target directly. A wrapper earns its place when it does something: fixes an argument, converts a type, or handles an error.

Bad:

```baml
function shipping_cost(weight_kg: float, distance_km: float) -> float {
    2.5 + weight_kg * 0.8 + distance_km * 0.01
}

function calculate_shipping(weight_kg: float, distance_km: float) -> float {
    shipping_cost(weight_kg, distance_km)
}

function order_total(subtotal: float, weight_kg: float, distance_km: float) -> float {
    subtotal + calculate_shipping(weight_kg, distance_km)
}
```

Good:

```baml
function shipping_cost(weight_kg: float, distance_km: float) -> float {
    2.5 + weight_kg * 0.8 + distance_km * 0.01
}

function order_total(subtotal: float, weight_kg: float, distance_km: float) -> float {
    subtotal + shipping_cost(weight_kg, distance_km)
}
```

## 30. Declare the error type implementors must throw

When you write a function type or interface method that others implement, declare the error
type they must throw. Each implementor converts its own errors to it, and a caller handles it
with `catch_all` and one named arm per type. Adding an error type later is then a compile
error in that caller. `throws unknown` gives up all of this: a caller can let the error
propagate, but whichever one handles it needs a `_` arm, and a `_` arm keeps compiling when a
new error appears.

Bad:

```baml
class Tool {
    name: string,
    run: (string) -> string throws unknown,
}

function answer(tool: Tool, input: string) -> string {
    (tool.run)(input) catch_all (e) {
        _ => "tool failed",
    }
}
```

Good:

```baml
class ToolFailed {
    tool: string,
    reason: string,
}

class Tool {
    name: string,
    run: (string) -> string throws ToolFailed,
}

function double_tool() -> Tool {
    Tool {
        name: "double",
        run: (input: string) -> string {
            let n = int.parse(input) catch (e) {
                baml.errors.ParseError => throw ToolFailed {
                    tool: "double",
                    reason: e.to_string(),
                },
            };
            `${n * 2}`
        },
    }
}

function answer(tool: Tool, input: string) -> string {
    (tool.run)(input) catch_all (e) {
        ToolFailed => `${e.tool} failed: ${e.reason}`,
    }
}
```

If an error of unknown type reaches you anyway, from code you don't control, convert it where
it enters with `baml.errors.UnknownError.from<ToolFailed>(e)` and declare
`throws ToolFailed | baml.errors.UnknownError`. Use this as a fallback, not as the contract.

## Project layout and conventions

1. For a multi-step LLM workflow, you can mirror its steps in the tree: one folder per step (`extract/`, `classify/`) and a top function that only calls the steps in order.
2. Every folder is a namespace, so add one for a part of the program that deserves its own name, not to tidy up. When a folder only gets crowded (past about 8 files), group related files in a folder starting with `_` (`_parsing/`), which adds no namespace.
3. AI functions and their output classes go in `<name>_prompt.baml` with no logic; the code around them in `<name>.baml`; tests in `<name>_test.baml`, or at the bottom of the source file, as in Rust.
4. Entry points take `client: ai.Client? = null` and pass it to every call; tests run offline on saved replies (`F@spec(args).parse(reply)`) or a fake client.
5. Mark the main steps of a workflow with `//#` comments; the BAML visualizer shows them. Annotate the flow, not every line:

```baml
function hello() -> string {
    //# Start loading data
    let greeting = "hello";
    //# Return the result
    greeting
}
```
