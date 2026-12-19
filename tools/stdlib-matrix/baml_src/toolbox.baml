class Toolbox {
    skill: string,
    doc_headings: string[],
    doc_bodies: map<string, string>,
    repo_root: string,
    scratch_root: string,
    baml_bin: string,
}

function build_toolbox(
    repo_root: string,
    type_system_file: string,
    baml_bin: string,
    skill: string,
    scratch_root: string,
) -> Toolbox {
    let sections = load_doc_sections(type_system_file);
    Toolbox {
        skill: skill,
        doc_headings: sections.headings,
        doc_bodies: sections.bodies,
        repo_root: repo_root,
        scratch_root: scratch_root,
        baml_bin: baml_bin,
    }
}

function search_limit() -> string {
    "25"
}

function tool_search(box: Toolbox, query: string) -> string {
    let text = query.trim();
    if (text.length() == 0) {
        return "search needs something to look for";
    }
    if (text.starts_with("-")) {
        return `"${text}" is not something to search for`;
    }
    run_baml(box, ["describe", "--search", "--limit", search_limit(), "--color", "never", text])
}

function describe_budget() -> string {
    "200"
}

function tool_describe(box: Toolbox, query: string) -> string {
    let name = query.trim();
    if (name.length() == 0) {
        return "describe needs a symbol name";
    }
    if (name.starts_with("-")) {
        return `"${name}" is not a symbol name`;
    }
    run_baml(box, ["describe", "--budget", describe_budget(), "--color", "never", name])
}

function strip_warnings(text: string) -> string {
    let kept: string[] = [];
    for (let line in text.lines()) {
        if (!line.starts_with("warning:")) {
            kept.push(line);
        }
    }
    kept.join("\n").trim()
}

function run_baml(box: Toolbox, args: string[]) -> string {
    let result = baml.sys.run(
        box.baml_bin,
        args = args,
        cwd = box.repo_root, env = null, timeout = baml.time.Duration.from_milliseconds(30000), input = "", capture_output = true,
    ) catch_all (error) {
        _ => {
            return `could not run the compiler: ${error}`;
        },
    };
    let out = baml.String.from_utf8(result.stdout) catch_all (_) {
        _ => "",
    };
    let err = baml.String.from_utf8(result.stderr) catch_all (_) {
        _ => "",
    };
    let text = `${out.trim()}\n${strip_warnings(err)}`.trim();
    if (text.length() == 0) {
        `the compiler said nothing (exit ${result.exit_code})`
    } else {
        text
    }
}

function examples_limit() -> int {
    20
}

function examples_paths() -> string[] {
    ["baml_language/crates/baml_builtins2/*.baml", "baml_language/crates/baml_tests/*.baml"]
}

function tool_examples(box: Toolbox, query: string) -> string {
    let needle = query.trim();
    if (needle.length() < 3) {
        return "examples needs at least three characters to search for";
    }
    let args = ["grep", "--no-color", "-n", "--fixed-strings", "-e", needle, "--"];
    for (let path in examples_paths()) {
        args.push(path);
    }
    let result = baml.sys.run(
        "git",
        args = args,
        cwd = box.repo_root, env = null, timeout = baml.time.Duration.from_milliseconds(20000), input = "", capture_output = true,
    ) catch_all (error) {
        _ => {
            return `could not search for examples: ${error}`;
        },
    };
    if (result.exit_code == 1) {
        return `no call sites for "${needle}" in the standard library or its tests`;
    }
    if (result.exit_code != 0) {
        return `could not search for examples: git grep exited ${result.exit_code}`;
    }
    let text = baml.String.from_utf8(result.stdout) catch_all (_) {
        _ => {
            return "could not search for examples: output was not valid UTF-8";
        },
    };
    let out: string[] = [];
    let total = 0;
    for (let line in text.lines()) {
        if (line.trim().length() > 0) {
            total += 1;
            if (out.length() < examples_limit()) {
                out.push(line.trim());
            }
        }
    }
    let header = if (total > out.length()) {
        `${total} call sites, first ${out.length()}:`
    } else {
        `${total} call sites:`
    };
    `${header}\n${out.join("\n")}`
}

class DocSections {
    headings: string[],
    bodies: map<string, string>,
}

function load_doc_sections(path: string) -> DocSections {
    let out = DocSections { headings: [], bodies: {} };
    let text = baml.fs.read(path) catch_all (_) {
        _ => {
            return out;
        },
    };
    let current = "";
    let buffer: string[] = [];
    for (let line in text.lines()) {
        if (line.starts_with("## ")) {
            if (current.length() > 0) {
                let _ = out.bodies.set(current, buffer.join("\n"));
            }
            current = line.slice(3, line.length()).trim();
            out.headings.push(current);
            buffer = [];
        } else if (current.length() > 0) {
            buffer.push(line);
        }
    }
    if (current.length() > 0) {
        let _ = out.bodies.set(current, buffer.join("\n"));
    }
    out
}

function tool_docs(box: Toolbox, query: string) -> string {
    if (box.doc_headings.length() == 0) {
        return "the type system documentation was not found";
    }
    let wanted = query.trim().to_lower_case();
    if (wanted.length() == 0) {
        return `sections: ${box.doc_headings.join(" · ")}`;
    }
    let found = "";
    for (let heading in box.doc_headings) {
        if (found.length() == 0 && heading.to_lower_case().includes(wanted)) {
            found = heading;
        }
    }
    if (found.length() == 0) {
        return `no section matches "${query}" — sections: ${box.doc_headings.join(" · ")}`;
    }
    `## ${found}\n${box.doc_bodies.get(found) ?? ""}`
}

function tool_names() -> string[] {
    ["describe", "search", "examples", "docs"]
}

function run_tool(box: Toolbox, name: string, argument: string) -> string {
    match (name.trim().to_lower_case()) {
        "describe" => tool_describe(box, argument),
        "search" => tool_search(box, argument),
        "examples" => tool_examples(box, argument),
        "docs" => tool_docs(box, argument),
        _ => `no tool is called "${name}" — the tools are ${tool_names().join(", ")}`,
    }
}

function skill_url() -> string {
    "https://raw.githubusercontent.com/BoundaryML/baml-skill/refs/heads/main/plugins/baml/skills/core/SKILL.md"
}

function looks_like_skill(text: string) -> bool {
    let body = text.trim();
    body.length() > 2000
        && !body.to_lower_case().starts_with("<!doctype")
        && !body.to_lower_case().starts_with("<html")
        && body.to_lower_case().includes("baml")
}

function load_skill(cache_file: string) -> string {
    let fetched = fetch_skill();
    if (fetched.length() > 0 && !looks_like_skill(fetched)) {
        report_progress(`the skill URL returned ${fetched.length()} bytes that do not look like the skill`);
    } else if (fetched.length() > 0) {
        let _ = baml.fs.write(cache_file, fetched) catch_all (_) {
            _ => null,
        };
        return fetched;
    }
    if (baml.fs.exists(cache_file)) {
        report_progress("could not fetch the BAML skill; using the cached copy");
        return baml.fs.read(cache_file) catch_all (_) {
            _ => "",
        };
    }
    throw baml.errors.InvalidArgument {
        message: `could not fetch the BAML skill from ${skill_url()} and no cached copy exists at ${cache_file}`,
    };
}

function skill_timeout() -> baml.time.Duration {
    baml.time.Duration.from_seconds(30)
}

function fetch_skill() -> string {
    let response = baml.http.fetch(skill_url(), timeout = skill_timeout()) catch_all (_) {
        _ => {
            return "";
        },
    };
    if (!response.ok()) {
        return "";
    }
    response.text() catch_all (_) {
        _ => "",
    }
}

function check_snippet(box: Toolbox, code: string) -> string? {
    if (code.trim().length() == 0) {
        return "the snippet is empty";
    }
    let directory = `${box.scratch_root}/${baml.random.SystemRandom.get().random(16).to_hex()}`;
    let outcome = check_snippet_in(box, directory, code) catch_all (error) {
        _ => `could not check the snippet: ${error}`,
    };
    let _ = baml.fs.remove_dir_all(directory) catch_all (_) {
        _ => null,
    };
    if (outcome.length() == 0) {
        null
    } else {
        outcome
    }
}

function check_snippet_in(
    box: Toolbox,
    directory: string,
    code: string,
) -> string throws baml.errors.InvalidArgument | baml.errors.Io | baml.errors.Timeout {
    baml.fs.mkdir(`${directory}/baml_src`, baml.fs.MkdirOptions { recursive: true });
    baml.fs.write(`${directory}/baml.toml`, "[package]\nname = \"snippet\"\n");
    baml.fs.write(`${directory}/baml_src/snippet.baml`, code);
    let result = baml.sys.run(
        box.baml_bin,
        args = ["check", "--color", "never", "--project-dir", directory],
        cwd = null, env = null, timeout = baml.time.Duration.from_milliseconds(60000), input = "", capture_output = true,
    );
    if (result.ok()) {
        return "";
    }
    let out = baml.String.from_utf8(result.stdout) catch_all (_) {
        _ => "",
    };
    let err = baml.String.from_utf8(result.stderr) catch_all (_) {
        _ => "",
    };
    let text = `${strip_warnings(out)}\n${strip_warnings(err)}`.trim();
    if (text.length() == 0) {
        `the snippet did not compile (exit ${result.exit_code})`
    } else {
        text
    }
}
