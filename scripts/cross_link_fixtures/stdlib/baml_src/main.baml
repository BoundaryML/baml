/// Each check returns `ok` or says what it saw, so one broken capability does
/// not hide the others.
function check_fs(dir: string) -> string {
    let base = dir + "/cross-link-fs";
    baml.fs.remove_dir_all(base);
    baml.fs.mkdir(base + "/nested", baml.fs.MkdirOptions { recursive: true });
    let path = base + "/nested/note.txt";
    let written = baml.fs.write(path, "héllo");
    let text = baml.fs.read(path);
    let entries = baml.fs.read_dir(base + "/nested");
    let is_file = baml.fs.metadata(path).is_file;
    baml.fs.remove_dir_all(base);
    let gone = !baml.fs.exists(path);
    if (written == 6 && text == "héllo" && entries.length() == 1 && is_file && gone) {
        "ok"
    } else {
        `bad(written=${written} text=${text} entries=${entries.length()} is_file=${is_file} gone=${gone})`
    }
}

function check_https(url: string) -> string {
    let response = baml.http.fetch(url, timeout = baml.time.Duration.from_seconds(60));
    let body = response.text();
    if (response.status_code == 200 && body.includes("\"schema\"")) {
        "ok"
    } else {
        `bad(status=${response.status_code} bytes=${body.length()})`
    }
}

function check_process() -> string {
    let child = baml.sys.shell("echo from-child", capture_output = true);
    let echoed = string.from_utf8(child.stdout).trim();
    let failed = baml.sys.shell("exit 7", capture_output = true);
    if (child.ok() && echoed == "from-child" && failed.exit_code == 7) {
        "ok"
    } else {
        `bad(echoed=${echoed} exit=${child.exit_code} failed=${failed.exit_code})`
    }
}

function check_time() -> string {
    let start = baml.time.Instant.now();
    baml.sys.sleep(baml.time.Duration.from_milliseconds(50));
    let waited = start.elapsed().to_milliseconds();
    // 2026-01-01T00:00:00Z
    if (start.to_timestamp_seconds() > 1767225600n && waited >= 45n && waited < 30000n) {
        "ok"
    } else {
        `bad(now=${start.to_timestamp_seconds()} waited_ms=${waited})`
    }
}

function check_random() -> string {
    let source = baml.random.SystemRandom.get();
    let first = source.random(32);
    let second = source.random(32);
    if (first.length() == 32 && second.length() == 32 && first != second) {
        "ok"
    } else {
        `bad(first=${first.length()} second=${second.length()})`
    }
}

function report(name: string, check: () -> string throws unknown) -> void {
    let result = check() catch (e) {
        _ => `threw(${e})`,
    };
    baml.io.println(`${name}=${result}`);
}

function main(dir: string, url: string) -> void {
    baml.io.println(`target=${baml.sys.host_target()}`);
    report("fs", () -> string { check_fs(dir) });
    report("process", () -> string { check_process() });
    report("time", () -> string { check_time() });
    report("random", () -> string { check_random() });
    report("https", () -> string { check_https(url) });
}
