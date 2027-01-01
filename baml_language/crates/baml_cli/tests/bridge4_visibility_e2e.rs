//! End-to-end integration tests for Bridge4 explicit export visibility
//! (`@baml.bridge.Export` + `[bridge.<name>.export]`, Proposal 2c).
//!
//! Covers:
//! 1. Full native `baml bridge build` + live Python runtime execution:
//!    - Explicit opt-in filtering (unexported classes/functions/methods excluded)
//!    - Partial field visibility (`visible = false`, `fields = false` + `visible = true`):
//!      physical `slot_index` remapping for get/set, disabled host constructor,
//!      redacted `repr()` hiding unexported fields
//!    - Pure opaque handles (`fields = false`)
//!    - Renaming (`name`, `rename`, `rename_all` on class fields-only, enum `rename_all`
//!      + `VariantTag`, function/method `name`/`rename`)
//!    - Auto-exported interfaces + hidden concrete implementors (`u32::MAX` handle,
//!      physical slot interface field get/set, dynamic dispatch surviving MIR DCE)
//!    - `_`-prefixed non-recursive type alias inlining
//!    - `throws unknown` redaction (`<unexported InternalDbError>`, no secret leak)
//!    - `[bridge.<name>.export].export_packages` with a real 3p path dependency
//!      (opaque `fields = false` default, `fields = true` override, tagged 3p method
//!      exported, unlisted-dep 3p method silently omitted, 3p enum exported)
//!    - `"baml"` auto-appended (`baml.media.Image` exported with `fields = true`
//!      without listing `"baml"` in `export_packages`)
//! 2. Diagnostics, warnings, and multi-SDK rules (`--sdk-only`):
//!    - Empty export set error
//!    - Unexported root class provenance chain error
//!    - Unlisted 3p package error
//!    - Orphan member tag hard errors (class field, class method, enum variant)
//!    - `name` + `rename` mutual exclusion error
//!    - Explicit rename collision error
//!    - Go lowercase-initial explicit rename hard error vs uppercase success
//!    - Ineffective bare `@baml.bridge.Export` inside `fields = false` warning
//!    - Rust & TypeScript codegen suppressing constructors for `!constructible` classes

mod common;

use std::{fs, path::Path, process::Command};

fn cli(args: &[&str], dir: &Path) -> std::process::Output {
    let bin_dir = common::baml_cli().parent().expect("bin dir").to_path_buf();
    let boundary_name = if cfg!(all(windows, target_env = "msvc")) {
        "bex2_boundary.lib"
    } else {
        "libbex2_boundary.a"
    };
    let boundary = bin_dir.join(boundary_name);
    Command::new(common::baml_cli())
        .current_dir(dir)
        .args(args)
        .env("BAML_HOME", common::shared_baml_home())
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("BAML_BOUNDARY_LIB", &boundary)
        .env("BAML_NATIVE_STD_LIB_DIR", &bin_dir)
        .env("CI", "true")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("DO_NOT_TRACK", "1")
        .env("BAML_TELEMETRY", "off")
        .output()
        .expect("spawn baml-cli")
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

const RUNTIME_MAIN_BAML: &str = r##"
// Unexported internal types — must never appear in generated SDK or leak in repr.
class InternalSecret {
    token: string
}

class InternalDbError {
    password: string
    code: int
}

function internal_helper() -> int {
    999
}

// Partial field visibility (slot 0 hidden, slot 1 exported+renamed, slot 2 hidden, slot 3 exported).
@baml.bridge.Export
class Session {
    @baml.bridge.Export(visible = false)
    secret: InternalSecret

    @baml.bridge.Export(name = "userName")
    user_name: string

    @baml.bridge.Export(visible = false)
    internal_id: int

    role: string

    @baml.bridge.Export
    function reveal_prefix(self) -> string {
        self.secret.token + ":" + self.internal_id.to_string()
    }

    function dump_secret(self) -> InternalSecret {
        self.secret
    }
}

// Opaque default (`fields = false`) with selective `visible = true` opt-in on slot 1.
@baml.bridge.Export(fields = false)
class Vault {
    key: string

    @baml.bridge.Export(visible = true)
    label: string

    @baml.bridge.Export
    function key_len(self) -> int {
        self.key.length()
    }
}

// Pure opaque handle (0 exported fields).
@baml.bridge.Export(fields = false)
class PureOpaque {
    secret: string

    @baml.bridge.Export
    function secret_len(self) -> int {
        self.secret.length()
    }
}

// Class rename_all (applies to fields only, NOT methods!) + field name override.
@baml.bridge.Export(rename_all = "camelCase")
class Metrics {
    total_count: int

    @baml.bridge.Export(name = "max_val")
    max_value: int

    @baml.bridge.Export
    function reset_all(self) -> int {
        self.total_count = 0;
        self.max_value = 0;
        0
    }
}

// Enum rename + rename_all + VariantTag override.
@baml.bridge.Export(name = "OrderStatus", rename_all = "snake_case")
enum RawOrderState {
    PendingReview,
    @baml.bridge.Export(name = "DONE")
    Completed,
}

// Auto-exported interface + hidden concrete implementor (name at slot 1, not slot 0).
interface Greeter {
    name: string
    function greet(self) -> string throws never
}

class HiddenBot {
    internal_slot: int
    name: string

    implements Greeter {
        function greet(self) -> string throws never {
            "bot:" + self.name
        }
    }
}

// Underscore-prefixed non-recursive type alias — inlined at use sites.
type _SecretAlias = string

// Generic unexported class (no exported fields) implementing a generic interface with a field.
interface Cell<T> {
    value: T
}

class HiddenCell<T> {
    value: T

    implements Cell<T> {}
}

// Hidden class registered via projection metadata (`T.Item`) must still redact in `repr`.
interface HasItem {
    type Item
    function item(self) -> Self.Item throws never
}

class HiddenProj {
    secret: string

    implements HasItem {
        type Item = string
        function item(self) -> string throws never {
            "public-item"
        }
    }
}

@baml.bridge.Export
function make_hidden_cell(v: int) -> Cell<int> {
    HiddenCell { value: v }
}

@baml.bridge.Export
function peek_item<T extends HasItem>(x: T) -> T.Item {
    x.item()
}

@baml.bridge.Export
function make_hidden_proj() -> HasItem<Item = string> {
    HiddenProj { secret: "proj-secret-never" }
}

@baml.bridge.Export
function open_session(name: string, role: string) -> Session {
    Session {
        secret: InternalSecret { token: "super-secret-token" },
        user_name: name,
        internal_id: 77,
        role: role,
    }
}

@baml.bridge.Export
function describe_session(s: Session) -> string {
    s.user_name + "@" + s.role + "#" + s.internal_id.to_string()
}

@baml.bridge.Export
function open_vault(label: string) -> Vault {
    Vault { key: "vault-private-key", label: label }
}

@baml.bridge.Export
function open_opaque() -> PureOpaque {
    PureOpaque { secret: "opaque-secret-value" }
}

@baml.bridge.Export(rename = "camelCase")
function get_metrics() -> Metrics {
    Metrics { total_count: 10, max_value: 42 }
}

@baml.bridge.Export
function echo_status(s: RawOrderState) -> RawOrderState {
    s
}

@baml.bridge.Export
function make_greeter() -> Greeter {
    HiddenBot { internal_slot: 123, name: "R2" }
}

@baml.bridge.Export
function echo_inlined(x: _SecretAlias) -> _SecretAlias {
    x + "!"
}

function _throw_any(v: unknown) -> int throws unknown {
    throw v;
}

@baml.bridge.Export
function fail_privately() -> int throws unknown {
    _throw_any(InternalDbError { password: "pw-leaked-never", code: 500 })
}

@baml.bridge.Export
function make_dep_opaque() -> dep_pkg.OpaqueHandle {
    dep_pkg.new_handle()
}

@baml.bridge.Export
function make_dep_record(label: string) -> dep_pkg.ExposedRecord {
    dep_pkg.ExposedRecord { label: label }
}

@baml.bridge.Export
function echo_dep_mode(m: dep_pkg.DepMode) -> dep_pkg.DepMode {
    m
}

@baml.bridge.Export
function make_image(url: string) -> baml.media.Image {
    baml.media.Image.from_url(url, "image/png")
}
"##;

const PY_VISIBILITY_HARNESS: &str = r#"
import asyncio
import baml_sdk
from baml_sdk.baml import BamlError
from baml_sdk import (
    Greeter,
    Metrics,
    OrderStatus,
    PureOpaque,
    Session,
    Vault,
    describe_session,
    echo_dep_mode,
    echo_inlined,
    echo_status,
    fail_privately,
    getMetrics,
    make_dep_opaque,
    make_dep_record,
    make_greeter,
    make_hidden_cell,
    make_hidden_proj,
    make_image,
    open_opaque,
    open_session,
    open_vault,
    peek_item,
)
from baml_sdk.vendor import dep_pkg
from baml_sdk.baml import media as baml_media

async def main():
    # 1. Unexported root symbols must not exist in SDK.
    assert not hasattr(baml_sdk, "InternalSecret")
    assert not hasattr(baml_sdk, "InternalDbError")
    assert not hasattr(baml_sdk, "internal_helper")
    assert not hasattr(baml_sdk, "HiddenBot")
    assert not hasattr(baml_sdk, "_SecretAlias")
    assert not hasattr(baml_sdk, "RawOrderState")
    assert not hasattr(baml_sdk, "get_metrics")

    # 2. Partial field visibility on Session (physical slot_index 1 & 3, non-constructible).
    try:
        Session("ada", "admin")
        raise AssertionError("Session should not be constructible from host")
    except TypeError:
        pass

    s = await open_session("ada", "admin")
    assert s.userName == "ada"
    assert s.role == "admin"
    assert not hasattr(s, "secret")
    assert not hasattr(s, "internal_id")
    assert not hasattr(s, "user_name")
    assert not hasattr(s, "dump_secret")

    # Mutate exported fields at remapped slots and verify BAML sees the changes + hidden slots intact.
    s.userName = "grace"
    s.role = "staff"
    assert s.userName == "grace"
    assert s.role == "staff"
    assert await describe_session(s) == "grace@staff#77"
    assert await s.reveal_prefix() == "super-secret-token:77"

    s_repr = repr(s)
    assert "super-secret-token" not in s_repr, f"secret leaked in repr: {s_repr}"
    assert "internal_id" not in s_repr, f"hidden field leaked in repr: {s_repr}"
    assert "grace" in s_repr, f"expected visible field in repr: {s_repr}"

    # 3. fields = false + selective visible = true on Vault (slot 1 exposed, slot 0 hidden).
    try:
        Vault("main")
        raise AssertionError("Vault should not be constructible from host")
    except TypeError:
        pass

    v = await open_vault("primary")
    assert v.label == "primary"
    assert not hasattr(v, "key")
    v.label = "backup"
    assert v.label == "backup"
    assert await v.key_len() == len("vault-private-key")
    v_repr = repr(v)
    assert "vault-private-key" not in v_repr, f"vault key leaked in repr: {v_repr}"

    # 4. Pure opaque handle.
    p = await open_opaque()
    assert not hasattr(p, "secret")
    assert await p.secret_len() == len("opaque-secret-value")
    p_repr = repr(p)
    assert "opaque-secret-value" not in p_repr, f"opaque secret leaked in repr: {p_repr}"

    # 5. Class rename_all (fields only!) + field name override + function rename.
    m = await getMetrics()
    assert m.totalCount == 10
    assert m.max_val == 42
    assert hasattr(m, "reset_all") and not hasattr(m, "resetAll")
    assert await m.reset_all() == 0
    assert m.totalCount == 0
    assert m.max_val == 0
    # Constructible class with renamed fields still constructs cleanly.
    m2 = Metrics(1, 2)
    assert m2.totalCount == 1 and m2.max_val == 2

    # 6. Enum rename + rename_all + VariantTag override.
    assert hasattr(OrderStatus, "pending_review")
    assert hasattr(OrderStatus, "DONE")
    assert await echo_status(OrderStatus.pending_review) == OrderStatus.pending_review
    assert await echo_status(OrderStatus.DONE) == OrderStatus.DONE

    # 7. Auto-exported interface + hidden concrete implementor (slot 1 field + dynamic vtable dispatch).
    g = await make_greeter()
    assert isinstance(g, Greeter)
    assert g.name == "R2"
    g.name = "C3PO"
    assert g.name == "C3PO"
    assert await g.greet() == "bot:C3PO"

    # 8. Underscore-prefixed alias inlining.
    assert await echo_inlined("hi") == "hi!"

    # 9. throws unknown redaction for unexported class.
    try:
        await fail_privately()
        raise AssertionError("expected fail_privately to throw")
    except BamlError as err:
        msg = f"{err} {repr(err)} {repr(getattr(err, 'value', None))}"
        assert "pw-leaked-never" not in msg, f"unexported error leaked secret: {msg}"
        assert "InternalDbError" in msg, f"expected class name in redacted error: {msg}"

    # 10. 3p package visibility (`export_packages = ["dep_pkg"]`):
    #     - OpaqueHandle defaults to fields = false, exports tagged ping(), silently omits leak_unlisted().
    h = await make_dep_opaque()
    assert not hasattr(h, "secret")
    assert not hasattr(h, "leak_unlisted")
    assert await h.ping() == "pong:dep-secret"
    assert "dep-secret" not in repr(h)
    try:
        dep_pkg.OpaqueHandle("x")
        raise AssertionError("3p OpaqueHandle should not be constructible")
    except (TypeError, NotImplementedError):
        pass

    #     - ExposedRecord has @baml.bridge.Export(fields = true) -> constructible with fields.
    rec = dep_pkg.ExposedRecord("hello")
    assert rec.label == "hello"
    rec2 = await make_dep_record("world")
    assert rec2.label == "world"

    #     - 3p enum exported atomically.
    assert await echo_dep_mode(dep_pkg.DepMode.Fast) == dep_pkg.DepMode.Fast
    assert await echo_dep_mode(dep_pkg.DepMode.Safe) == dep_pkg.DepMode.Safe

    # 11. `"baml"` auto-appended: baml.media.Image works without listing `"baml"` in export_packages.
    img = await make_image("https://example.com/a.png")
    assert isinstance(img, baml_media.Image)

    # 12. Writing a hidden field through a generic interface resolves concrete receiver type args.
    cell = await make_hidden_cell(10)
    assert cell.value == 10
    cell.value = 99
    assert cell.value == 99

    # 13. Projection-registered hidden class stays redacted in repr (no CWE-200 leak).
    hp = await make_hidden_proj()
    assert await hp.item() == "public-item"
    hp_repr = repr(hp)
    assert "proj-secret-never" not in hp_repr, f"projection-registered hidden class leaked in repr: {hp_repr}"

    print("ALL_BRIDGE4_VISIBILITY_PYTHON_OK")

asyncio.run(main())
"#;

#[test]
fn bridge4_visibility_python_runtime_e2e() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();

    // Unlisted transitive 3p package referenced by one method on `dep_pkg.OpaqueHandle`.
    let unlisted = root.join("unlisted_pkg");
    write_file(
        &unlisted.join("baml.toml"),
        "[package]\nname = \"unlisted_pkg\"\nversion = \"0.1.0\"\n",
    );
    write_file(
        &unlisted.join("baml_src/main.baml"),
        "class Hidden { x: int }\n",
    );

    // Listed 3p dependency package.
    let dep = root.join("dep_pkg");
    write_file(
        &dep.join("baml.toml"),
        r#"[package]
name = "dep_pkg"
version = "0.1.0"

[dependencies]
unlisted_pkg = { path = "../unlisted_pkg" }
"#,
    );
    write_file(
        &dep.join("baml_src/main.baml"),
        r#"
class OpaqueHandle {
    secret: string

    @baml.bridge.Export
    function ping(self) -> string {
        "pong:" + self.secret
    }

    @baml.bridge.Export
    function leak_unlisted(self) -> unlisted_pkg.Hidden {
        unlisted_pkg.Hidden { x: 1 }
    }
}

@baml.bridge.Export(fields = true)
class ExposedRecord {
    label: string
}

enum DepMode {
    Fast,
    Safe,
}

function new_handle() -> OpaqueHandle {
    OpaqueHandle { secret: "dep-secret" }
}
"#,
    );

    // Root package.
    let app = root.join("app");
    write_file(
        &app.join("baml.toml"),
        r#"[package]
name = "bridge4_vis_test"
version = "0.1.0"

[dependencies]
dep_pkg = { path = "../dep_pkg" }

[bridge.py]
language = "python"
backend = "native"
naming_convention = "preserve-case"
client_mode = "async"
destination = "gen/py"

[bridge.py.export]
export_packages = ["dep_pkg"]
"#,
    );
    write_file(&app.join("baml_src/main.baml"), RUNTIME_MAIN_BAML);

    let out = cli(&["bridge", "build"], &app);
    assert!(
        out.status.success(),
        "baml bridge build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let gen_py = app.join("gen/py");
    assert!(gen_py.join("baml_sdk/__init__.py").is_file());

    let script = app.join("run_visibility.py");
    fs::write(&script, PY_VISIBILITY_HARNESS).unwrap();

    let py = std::env::var("BAML_NATIVE_E2E_PYTHON").unwrap_or_else(|_| "python3".to_string());
    let run = Command::new(py)
        .arg(&script)
        .env("PYTHONPATH", &gen_py)
        .output()
        .expect("run python harness");
    assert!(
        run.status.success(),
        "Python Bridge4 visibility E2E failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("ALL_BRIDGE4_VISIBILITY_PYTHON_OK"),
        "missing success marker: {stdout}"
    );
}

#[test]
fn bridge4_visibility_diagnostics_and_multi_sdk_rules_e2e() {
    // 1. Empty export set -> error.
    {
        let tmp = tempfile::tempdir().unwrap();
        write_file(
            &tmp.path().join("baml.toml"),
            "[package]\nname = \"empty_vis\"\n\n[bridge.py]\nlanguage = \"python\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"gen\"\n",
        );
        write_file(
            &tmp.path().join("baml_src/main.baml"),
            "function hidden() -> int { 1 }\n",
        );
        let out = cli(&["bridge", "build", "--sdk-only"], tmp.path());
        assert!(!out.status.success());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("no symbols are marked with `@baml.bridge.Export`"),
            "stderr:\n{stderr}"
        );
    }

    // 2. Unexported root class in exported signature -> provenance chain error.
    {
        let tmp = tempfile::tempdir().unwrap();
        write_file(
            &tmp.path().join("baml.toml"),
            "[package]\nname = \"priv_vis\"\n\n[bridge.py]\nlanguage = \"python\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"gen\"\n",
        );
        write_file(
            &tmp.path().join("baml_src/main.baml"),
            "class Secret { token: string }\n@baml.bridge.Export\nfunction leak() -> Secret { Secret { token: \"x\" } }\n",
        );
        let out = cli(&["bridge", "build", "--sdk-only"], tmp.path());
        assert!(!out.status.success());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("Secret") && stderr.contains("is not exported"),
            "stderr:\n{stderr}"
        );
    }

    // 3. Unlisted 3p package -> error naming package & export_packages.
    {
        let tmp = tempfile::tempdir().unwrap();
        let dep = tmp.path().join("dep");
        write_file(&dep.join("baml.toml"), "[package]\nname = \"dep\"\n");
        write_file(
            &dep.join("baml_src/main.baml"),
            "class Token { v: string }\n",
        );
        let app = tmp.path().join("app");
        write_file(
            &app.join("baml.toml"),
            "[package]\nname = \"app\"\n\n[dependencies]\ndep = { path = \"../dep\" }\n\n[bridge.py]\nlanguage = \"python\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"gen\"\n",
        );
        write_file(
            &app.join("baml_src/main.baml"),
            "@baml.bridge.Export\nfunction get_tok() -> dep.Token { dep.Token { v: \"a\" } }\n",
        );
        let out = cli(&["bridge", "build", "--sdk-only"], &app);
        assert!(!out.status.success());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("export_packages") && stderr.contains("dep"),
            "stderr:\n{stderr}"
        );
    }

    // 4. Orphan member tags on unexported class/enum -> hard errors.
    {
        let tmp = tempfile::tempdir().unwrap();
        write_file(
            &tmp.path().join("baml.toml"),
            "[package]\nname = \"orphan_vis\"\n\n[bridge.py]\nlanguage = \"python\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"gen\"\n",
        );
        write_file(
            &tmp.path().join("baml_src/main.baml"),
            r#"
class UnexportedCls {
    @baml.bridge.Export
    a: int

    @baml.bridge.Export
    function f(self) -> int { self.a }
}
enum UnexportedEnum {
    @baml.bridge.Export(name = "X")
    A,
}
@baml.bridge.Export
function ok() -> int { 1 }
"#,
        );
        let out = cli(&["bridge", "build", "--sdk-only"], tmp.path());
        assert!(!out.status.success());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("UnexportedCls.a"), "stderr:\n{stderr}");
        assert!(stderr.contains("UnexportedCls.f"), "stderr:\n{stderr}");
        assert!(stderr.contains("UnexportedEnum.A"), "stderr:\n{stderr}");
    }

    // 5a. Mutual exclusion (`name` + `rename`) -> hard error.
    {
        let tmp = tempfile::tempdir().unwrap();
        write_file(
            &tmp.path().join("baml.toml"),
            "[package]\nname = \"rename_err\"\n\n[bridge.py]\nlanguage = \"python\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"gen\"\n",
        );
        write_file(
            &tmp.path().join("baml_src/main.baml"),
            r#"
@baml.bridge.Export(name = "Foo", rename = "camelCase")
function bad_both() -> int { 1 }
"#,
        );
        let out = cli(&["bridge", "build", "--sdk-only"], tmp.path());
        assert!(!out.status.success());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("cannot specify both `name` and `rename`"),
            "stderr:\n{stderr}"
        );
    }

    // 5b. Explicit rename collision between fields -> hard error.
    {
        let tmp = tempfile::tempdir().unwrap();
        write_file(
            &tmp.path().join("baml.toml"),
            "[package]\nname = \"collide_err\"\n\n[bridge.py]\nlanguage = \"python\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"gen\"\n",
        );
        write_file(
            &tmp.path().join("baml_src/main.baml"),
            r#"
@baml.bridge.Export
class Collide {
    @baml.bridge.Export(name = "same")
    a: int
    @baml.bridge.Export(name = "same")
    b: int
}
"#,
        );
        let out = cli(&["bridge", "build", "--sdk-only"], tmp.path());
        assert!(!out.status.success());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("collides") || stderr.contains("same"),
            "stderr:\n{stderr}"
        );
    }

    // 6. Go lowercase-initial explicit rename -> hard build error (no auto-uppercase!).
    {
        let tmp = tempfile::tempdir().unwrap();
        write_file(
            &tmp.path().join("baml.toml"),
            "[package]\nname = \"go_lower\"\n\n[bridge.go]\nlanguage = \"go\"\nnaming_convention = \"language\"\nsdk_import_path = \"example.com/go_lower/baml_sdk\"\ndestination = \"gen\"\n",
        );
        write_file(
            &tmp.path().join("baml_src/main.baml"),
            "@baml.bridge.Export(name = \"userId\")\nfunction get_user_id() -> int { 1 }\n",
        );
        let out = cli(&["bridge", "build", "--sdk-only"], tmp.path());
        assert!(!out.status.success());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("lowercase") && stderr.contains("Go"),
            "stderr:\n{stderr}"
        );
    }

    // 7. Go uppercase explicit rename succeeds, warning on bare `@Export` in `fields = false`
    //    emits warning, and Rust/TS suppress constructors for partial-visibility classes.
    {
        let tmp = tempfile::tempdir().unwrap();
        write_file(
            &tmp.path().join("baml.toml"),
            r#"[package]
name = "multi_sdk_vis"

[bridge.go]
language = "go"
naming_convention = "language"
sdk_import_path = "example.com/multi_sdk_vis/baml_sdk"
destination = "gen/go"

[bridge.rust]
language = "rust"
naming_convention = "language"
client_mode = "sync"
destination = "gen/rust"

[bridge.ts]
language = "typescript"
naming_convention = "preserve-case"
client_mode = "async"
destination = "gen/ts"
"#,
        );
        write_file(
            &tmp.path().join("baml_src/main.baml"),
            r#"
@baml.bridge.Export(fields = false)
class WarnPartial {
    @baml.bridge.Export
    still_hidden: int

    @baml.bridge.Export(visible = true, name = "PublicLabel")
    label: string
}

@baml.bridge.Export(name = "GetPartial")
function get_partial() -> WarnPartial {
    WarnPartial { still_hidden: 1, label: "hi" }
}
"#,
        );
        let out = cli(&["bridge", "build", "--sdk-only"], tmp.path());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "stderr:\n{stderr}");
        assert!(
            stderr.contains("still_hidden") && stderr.contains("visible = true"),
            "expected ineffective field tag warning on stderr:\n{stderr}"
        );

        let go_fns = fs::read_to_string(tmp.path().join("gen/go/baml_sdk/native_functions.go"))
            .expect("go native_functions.go");
        assert!(go_fns.contains("func GetPartial("), "{go_fns}");

        let rust_lib = fs::read_to_string(tmp.path().join("gen/rust/baml_sdk/src/lib.rs"))
            .expect("rust lib.rs");
        assert!(
            rust_lib.contains("pub fn GetPartial(") || rust_lib.contains("pub fn get_partial("),
            "{rust_lib}"
        );
        // Non-constructible Rust class must NOT emit a `pub fn new` inside `impl WarnPartial`.
        let warn_impl = rust_lib
            .split("impl WarnPartial {")
            .nth(1)
            .and_then(|s| s.split("\n}").next())
            .expect("expected `impl WarnPartial` block in Rust lib.rs");
        assert!(
            !warn_impl.contains("pub fn new"),
            "partial-visibility Rust class should not expose constructor:\n{warn_impl}"
        );

        let ts_index =
            fs::read_to_string(tmp.path().join("gen/ts/baml_sdk/index.ts")).expect("ts index.ts");
        assert!(ts_index.contains("GetPartial"), "{ts_index}");
        assert!(
            ts_index.contains("cannot be constructed directly from TypeScript"),
            "partial-visibility TS class should forbid host construction:\n{ts_index}"
        );
    }

    // 10. `visible = !true` evaluates identically to `visible = false`.
    {
        let tmp = tempfile::tempdir().unwrap();
        write_file(
            &tmp.path().join("baml.toml"),
            "[package]\nname = \"neg_bool\"\n\n[bridge.py]\nlanguage = \"python\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"gen/py\"\n",
        );
        write_file(
            &tmp.path().join("baml_src/main.baml"),
            r#"
class HiddenInner {
    secret: string
}

@baml.bridge.Export
class Holder {
    public_id: int

    @baml.bridge.Export(visible = !true)
    inner: HiddenInner
}

@baml.bridge.Export
function make_holder() -> Holder {
    Holder { public_id: 7, inner: HiddenInner { secret: "topsecret" } }
}
"#,
        );
        let out = cli(&["bridge", "build", "--sdk-only"], tmp.path());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "`visible = !true` should hide `inner` so HiddenInner does not leak:\n{stderr}"
        );
        let py_index =
            fs::read_to_string(tmp.path().join("gen/py/baml_sdk/__init__.py")).expect("py init");
        assert!(py_index.contains("public_id"), "{py_index}");
        assert!(
            !py_index.contains("def inner("),
            "field with visible = !true must not be exported:\n{py_index}"
        );
    }

    // 11. `baml build --shared` propagates bridge visibility errors instead of falling back.
    {
        let tmp = tempfile::tempdir().unwrap();
        write_file(
            &tmp.path().join("baml.toml"),
            "[package]\nname = \"shared_err\"\n",
        );
        write_file(
            &tmp.path().join("baml_src/main.baml"),
            "class Secret { token: string }\n@baml.bridge.Export\nfunction leak() -> Secret { Secret { token: \"x\" } }\n",
        );
        let out = cli(&["build", "--shared"], tmp.path());
        assert!(
            !out.status.success(),
            "`baml build --shared` must fail when bridge visibility validation fails"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("Secret") && stderr.contains("is not exported"),
            "stderr:\n{stderr}"
        );
    }
}
