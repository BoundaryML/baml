function ensure(ok: bool, message: string) -> null throws baml.errors.InvalidArgument {
    if (!ok) {
        throw baml.errors.InvalidArgument { message: message };
    }
    null
}

function windows() -> bool {
    baml.sys.host_target().includes("windows")
}

function cli_name() -> string {
    if (windows()) {
        "baml-cli.exe"
    } else {
        "baml-cli"
    }
}

function home() -> string? {
    let value = baml.sys.home_dir() ?? "";
    if (value == "") {
        null
    } else {
        value
    }
}

function baml_home() -> string {
    let override = (baml.env.get("BAML_HOME") ?? "").trim();
    if (override) {
        return override;
    }
    match (home()) {
        borrow directory: string => `${directory}/.baml`,
        null => ".baml",
    }
}

function config_path() -> string {
    `${baml_home()}/config.toml`
}

function state_path() -> string {
    `${baml_home()}/state.toml`
}

function toolchains() -> string {
    `${baml_home()}/toolchains`
}

function channel(value: string) -> bool {
    CHANNEL_NAMES.some((name) -> bool { name == value })
}

function is_path(value: string) -> bool {
    value.starts_with("~")
        || value.starts_with(".")
        || value.includes("/")
        || (windows() && value.includes("\\"))
}

function version(value: string) -> null {
    ManagedVersion.new(value);
    null
}

function validate_selector(value: string) -> null {
    if (!channel(value) && !is_path(value)) {
        version(value);
    }
    null
}

function parent(path: string) -> string {
    baml.path.parent(path) ?? path
}

function absolute(raw: string, base: string) -> string {
    let path = baml.path.absolute(raw.trim(), base = base);
    if (
        windows()
            && !baml.fs.exists(path)
            && !path.ends_with(".exe")
            && baml.fs.exists(`${path}.exe`)
    ) {
        path = `${path}.exe`;
    }
    path
}

function normalized(value: string, base: string) -> string {
    if (is_path(value)) {
        absolute(value, base)
    } else {
        value.trim()
    }
}

function read_text(path: string) -> string {
    if (!baml.fs.exists(path)) {
        return "";
    }
    baml.fs.read(path)
}

function document(path: string) -> baml.toml.Table {
    let text = read_text(path) catch (error) {
        baml.errors.Io => fail(`${path}: ${error.message}`),
    };
    parse_document(path, text)
}

function parse_document(path: string, text: string) -> baml.toml.Table
    throws baml.errors.InvalidArgument
{
    baml.toml.Table.parse(text) catch (error) {
        baml.toml.ParseError => fail(`${path}: ${error.message}`),
    }
}

function table_at(table: baml.toml.Table, key: string, origin: string) -> baml.toml.Table?
    lends { table }
{
    match (table.items.get(key)) {
        null => {
            lend null;
        },
        borrow value: baml.toml.Table => {
            lend value;
        },
        _ => throw baml.errors.InvalidArgument {
            message: `${origin}: ${key} must be a table`,
        },
    }
}

function string_at(table: baml.toml.Table, key: string, origin: string) -> string? {
    match (table.items.get(key)) {
        null => null,
        borrow value: string => value,
        _ => throw baml.errors.InvalidArgument {
            message: `${origin}: ${key} must be a string`,
        },
    }
}

function canonical_directory(path: string) -> string {
    let resolved = baml.fs.canonicalize(path);
    // The parent walker uses ordinary separators; Windows verbatim paths do not.
    if (windows() && resolved.starts_with("\\\\?\\UNC\\")) {
        return `//${resolved.slice(8, resolved.length()).replace_all("\\", "/")}`;
    }
    if (windows() && resolved.starts_with("\\\\?\\")) {
        resolved = resolved.slice(4, resolved.length());
    }
    resolved.replace_all("\\", "/")
}

// The files that can set this project's toolchain, the one that counts first:
// the closest baml.toml, then the baml.workspace.toml its workspace starts at.
function project_manifests(start: string? = null) -> string[] {
    let dir = canonical_directory(start ?? baml.sys.current_dir());
    let boundary = match (home()) {
        borrow directory: string => {
            if (baml.fs.exists(directory)) {
                canonical_directory(directory)
            } else {
                directory
            }
        },
        null => null,
    };
    let found: string[] = [];
    while (true) {
        let package = `${dir}/baml.toml`;
        if (found.length() == 0 && baml.fs.exists(package)) {
            found.push(package);
        }
        // A package above a workspace is not part of it.
        let workspace = `${dir}/baml.workspace.toml`;
        if (baml.fs.exists(workspace)) {
            found.push(workspace);
            return found;
        }
        let next = parent(dir);
        let at_home = match (boundary) {
            borrow directory: string => dir.replace_all("\\", "/") == directory.replace_all("\\", "/"),
            null => false,
        };
        if (dir == next || at_home) {
            return found;
        }
        dir = next;
    }
}

function validate_channel(table: baml.toml.Table, origin: string) -> string {
    let active =
        string_at(table, "active_version", origin) ?? fail(`${origin}: active_version is required`);
    version(active);
    ensure(
        string_at(table, "resolved_at", origin) != null
            && string_at(table, "manifest_path", origin) != null,
        `${origin}: incomplete channel state`,
    );
    string_at(table, "manifest_base_url", origin);
    active
}

function write_atomic(path: string, text: string) -> null {
    baml.fs.write_atomic(path, text.to_utf8());
    null
}

function try_lock(path: string) -> baml.fs.Lock? {
    baml.fs.lock(path, 0) catch (error) {
        baml.errors.Io { message } => {
            if (message == "Timed out waiting for filesystem lock") {
                null
            } else {
                throw baml.errors.Io { message: message };
            }
        },
    }
}

function start_detached(program: string, args: string[]) -> null {
    let child = baml.sys.subprocess(
        program,
        args = args,
        detached = true,
        stdin = "ignore",
        stdout = "ignore",
        stderr = "ignore",
    );
    child.close();
    null
}

function _edit_table(
    mut table: baml.toml.Table,
    path: string[],
    idx: int,
    own value: baml.toml.Item,
    remove: string[],
) -> void {
    if (idx < path.length() - 1) {
        _edit_table(mut table.table(path[idx]), path, idx + 1, own value, remove);
        return;
    }
    let key = path[idx];
    if (table.get(key) == null) {
        for (let previous in remove) {
            if (previous != key && table.get(previous) != null) {
                table.rename(previous, key);
                break;
            }
        }
    }
    for (let previous in remove) {
        if (previous != key) {
            table.remove(previous);
        }
    }
    table.set(key, own value);
}

function edit_config(
    text: string,
    path: string[],
    own value: baml.toml.Item,
    remove: string[] = [],
) -> string {
    own document = baml.toml.Table.parse(text);
    _edit_table(mut document, path, 0, own value, remove);
    document.to_string()
}

function selection_document(
    path: string,
    original: string,
    selected: string,
    global: bool,
) -> string {
    if (global) {
        UserConfiguration.new(original);
    } else {
        ProjectConfiguration.new(path, original);
    }
    let updated = if (global) {
        edit_config(original, ["default", "selector"], selected)
    } else {
        let key = if (is_path(selected)) {
            "path"
        } else if (channel(selected)) {
            "channel"
        } else {
            "version"
        };
        edit_config(original, ["toolchain", key], selected, remove = [
            "version",
            "channel",
            "path",
        ])
    };
    if (global) {
        UserConfiguration.new(updated);
    } else {
        ProjectConfiguration.new(path, updated);
    }
    updated
}

function verify_local(path: string, source: string) -> null {
    ensure(
        baml.fs.exists(path),
        `toolchain binary not found: ${path}\n  set by ${source}`,
    );
    let metadata = baml.fs.metadata(path);
    ensure(
        !metadata.is_dir,
        `toolchain path is a directory: ${path}\n  set by ${source}`,
    );
    ensure(
        metadata.is_file && metadata.is_executable,
        `toolchain is not executable: ${path}\n  set by ${source}`,
    );
    ensure(
        baml.fs.canonicalize(path) != baml.fs.canonicalize(baml.sys.current_exe()),
        `toolchain path points at the baml wrapper itself: ${path}`,
    );
    null
}

function verify_managed(value: string) -> null {
    version(value);
    let installation = `${toolchains()}/${value}`;
    let repair = `BAML toolchain ${value} is damaged. Run: baml toolchain install ${value} --force`;
    ensure(baml.fs.exists(installation), repair);
    ensure(baml.fs.metadata(installation).is_dir, repair);
    ensure(baml.fs.exists(`${installation}/VERSION`), repair);
    ensure(
        baml.fs.read(`${installation}/VERSION`).trim() == value,
        repair,
    );
    verify_local(`${installation}/bin/${cli_name()}`, repair);
    null
}

class ProjectShape {
    package: PackageShape?,
    dependencies: map<string, DependencyShape>?,
    scripts: map<string, string | string[]>?,
    @sap.Alias(name = "bridge")
    bridges: map<string, BridgeShape>?,
    @sap.Alias(name = "test")
    test_settings: TestShape?,
    build: BuildShape?,
    telemetry: TelemetryShape?,
    boundary: BoundaryShape?,
}

class PackageShape {
    name: string?,
    version: string?,
    prelude: bool?,
}

class DependencyShape {
    path: string?,
    workspace: bool?,
}

class BridgeShape {
    language: string?,
    recipe: string?,
    naming_convention: string?,
    client_mode: string?,
    destination: string?,
    sdk_import_path: string?,
    package_name: string?,
    max_typed_union_arity: int?,
}

class TestShape {
    default: string?,
    profiles: map<string, TestProfileShape>?,
}

class TestProfileShape {
    args: string[]?,
}

class BuildShape {
    gc: map<string, baml.json.json>?,
    env_var_names: map<string, string>?,
}

class TelemetryShape {
    build: ArtifactTelemetryShape?,
    bridge: ArtifactTelemetryShape?,
}

class ArtifactTelemetryShape {
    embed_telemetry_api_key_from_env_var: string?,
    embed_telemetry_env: string?,
}

class BoundaryShape {
    project: string?,
    api_url: string?,
}

function installation_present(value: string) -> bool {
    if (baml.fs.exists(`${toolchains()}/${value}`)) {
        return true;
    }
    if (!baml.fs.exists(toolchains())) {
        return false;
    }
    baml.fs.read_dir(toolchains()).some((entry) -> bool {
        entry.name == value
    })
}

function validate_strings(table: baml.toml.Table, keys: string[], origin: string) -> null {
    for (let key in keys) {
        string_at(table, key, origin);
    }
    null
}

function validate_string_items(items: baml.toml.Item[], origin: string) -> null {
    for (borrow item in items) {
        match (item) {
            string => {},
            _ => {
                ensure(false, `${origin}: expected a string array`);
            },
        }
    }
    null
}

function remove_installation_entry(path: string) -> null {
    baml.fs.remove_dir_all(path) catch (error) {
        baml.errors.Io => {
            baml.fs.remove(path);
        },
    };
    null
}

class ToolchainResolution {
    schema_version: int,
    selector: string,
    version: string?,
    source: string,
    wrapper_path: string,
    toolchain_path: string,
    managed: bool,
    installed: bool,
    mut available_releases: map<string, string>,
}
