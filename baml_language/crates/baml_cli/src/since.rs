use std::{
    collections::{BTreeMap, HashMap},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, anyhow, bail};
use baml_test_impact::{Assumptions, ImpactGraph, Selection, USES_OTHER_PACKAGES};

use crate::project_load::{ResolvedProject, build_db_from_sources};

pub(crate) struct Impact {
    pub(crate) rev: String,
    pub(crate) selection: Selection,
    pub(crate) uses_others: bool,
    pub(crate) assumptions: Assumptions,
}

pub(crate) fn spawn(
    resolved: &ResolvedProject,
    rev: &str,
    assumptions: Assumptions,
) -> std::thread::JoinHandle<Result<Impact>> {
    let resolved = resolved.clone();
    let rev = rev.to_string();
    std::thread::Builder::new()
        .name("baml-test-impact".into())
        .stack_size(64 * 1024 * 1024)
        .spawn(move || {
            let baseline = (|| {
                let root = dunce_canonical(&resolved.package.root)?;
                let (top, commit) = resolve(&root, &rev)?;
                Ok::<_, anyhow::Error>((root, top, commit))
            })()
            .with_context(|| format!("could not select the tests changed since `{rev}`"))?;
            let (root, top, commit) = baseline;
            let failed = |err: anyhow::Error| format!("could not compare with `{rev}`: {err:#}");
            let changed = changed_dependency(&resolved, &root, &top, &commit);
            let (uses_others, selection) = match changed.map_err(&failed) {
                Ok(Some(reason)) => (true, all(reason)),
                Ok(None) => {
                    let selection = analyze(&resolved, &rev, &assumptions, &root, &top, &commit)
                        .unwrap_or_else(|err| all(failed(err)));
                    let uses_others = matches!(&selection, Selection::All { reasons }
                        if reasons.iter().all(|reason| reason == USES_OTHER_PACKAGES));
                    (uses_others, selection)
                }
                Err(reason) => (false, all(reason)),
            };
            Ok(Impact {
                rev,
                selection,
                uses_others,
                assumptions,
            })
        })
        .expect("spawning a thread")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Added,
    Modified,
    Deleted,
}

pub(crate) fn files_at(
    root: &Path,
    rev: &str,
    paths: impl Iterator<Item = PathBuf>,
) -> Result<HashMap<PathBuf, Option<String>>> {
    let root = dunce_canonical(root)?;
    let (top, commit) = resolve(&root, rev)?;
    let paths: Vec<(PathBuf, Option<String>)> = paths
        .map(|path| {
            let rel = dunce_canonical(&path).ok().and_then(|abs| {
                Some(
                    abs.strip_prefix(&top)
                        .ok()?
                        .to_string_lossy()
                        .replace('\\', "/"),
                )
            });
            (path, rel)
        })
        .collect();
    let blobs = git_blobs(
        &top,
        &commit,
        paths.iter().filter_map(|(_, rel)| rel.as_deref()),
    )?;
    let mut blobs = blobs.into_iter();
    Ok(paths
        .into_iter()
        .map(|(path, rel)| {
            let text = rel
                .and_then(|_| blobs.next().flatten())
                .map(|blob| String::from_utf8_lossy(&blob).into_owned());
            (path, text)
        })
        .collect())
}

pub fn head_exists(root: &Path) -> bool {
    resolve(root, "HEAD").is_ok()
}

fn resolve(root: &Path, rev: &str) -> Result<(PathBuf, String)> {
    let top = PathBuf::from(
        String::from_utf8(git(root, &["rev-parse", "--show-toplevel"])?)
            .context("git printed a non-UTF-8 path")?
            .trim_end_matches(['\n', '\r']),
    );
    let top = dunce_canonical(&top)?;
    let commit = String::from_utf8(git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &format!("{rev}^{{commit}}"),
        ],
    )?)
    .context("git printed a non-UTF-8 revision")?
    .trim()
    .to_string();
    if commit.is_empty() {
        bail!("unknown revision `{rev}`");
    }
    Ok((top, commit))
}

fn analyze(
    resolved: &ResolvedProject,
    rev: &str,
    assumptions: &Assumptions,
    root: &Path,
    top: &Path,
    commit: &str,
) -> Result<Selection> {
    let pathspec = root.to_string_lossy().into_owned();
    let head: BTreeMap<PathBuf, &str> = resolved
        .package
        .files
        .iter()
        .map(|(path, text)| Ok((dunce_canonical(path)?, text.as_str())))
        .collect::<Result<_>>()?;

    let mut changes: BTreeMap<String, Change> = BTreeMap::new();
    let diff = git(
        top,
        &[
            "--literal-pathspecs",
            "diff",
            "--name-status",
            "--no-renames",
            "-z",
            commit,
            "--",
            &pathspec,
        ],
    )?;
    let mut fields = diff.split(|&b| b == 0).filter(|f| !f.is_empty());
    while let Some(status) = fields.next() {
        let path = fields
            .next()
            .ok_or_else(|| anyhow!("git diff printed a status without a path"))?;
        let path = String::from_utf8(path.to_vec()).context("git printed a non-UTF-8 path")?;
        let change = match status.first() {
            Some(b'A') => Change::Added,
            Some(b'M' | b'T') => Change::Modified,
            Some(b'D') => Change::Deleted,
            _ => {
                return Ok(all(format!(
                    "`{path}` has status `{}` in `git diff`",
                    String::from_utf8_lossy(status)
                )));
            }
        };
        changes.insert(path, change);
    }
    let untracked = git(
        top,
        &[
            "--literal-pathspecs",
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            &pathspec,
        ],
    )?;
    for path in untracked.split(|&b| b == 0).filter(|p| !p.is_empty()) {
        let path = String::from_utf8(path.to_vec()).context("git printed a non-UTF-8 path")?;
        let absolute = top.join(&path);
        if is_cli_output(root, &absolute) {
            continue;
        }
        changes.insert(path, Change::Added);
    }
    let source_dir = baml_db::project_source_root(root);
    let is_source = |path: &Path| {
        path.extension()
            .is_some_and(|extension| extension == "baml")
            && path.starts_with(&source_dir)
            && !path
                .ancestors()
                .skip(1)
                .take_while(|dir| *dir != source_dir)
                .any(|dir| dir.join(baml_db::BAML_TOML).is_file())
    };
    for (path, change) in &changes {
        let absolute = top.join(path);
        if head.contains_key(&absolute) || *change == Change::Deleted && is_source(&absolute) {
            continue;
        }
        if path.ends_with(".baml") {
            return Ok(all(format!(
                "`{path}` changed, but the project does not load it"
            )));
        }
        return Ok(all(format!("`{path}` changed and is not a `.baml` source")));
    }
    if let Some(reason) = changed_ancestor_attributes(root, top, commit)? {
        return Ok(all(reason));
    }
    if let Some(reason) = hidden_edits(top, &pathspec, commit, &head, &changes)? {
        return Ok(all(reason));
    }

    let project = root
        .strip_prefix(top)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    let tree = git_tree(top, commit, &project)?;
    if let Some((path, _)) = tree.iter().find(|(_, entry)| entry.mode == "160000") {
        return Ok(all(format!(
            "`{path}` is a submodule, whose changes git does not fully report"
        )));
    }
    let prefix = if project.is_empty() {
        String::new()
    } else {
        format!("{project}/")
    };
    let source_prefix = format!("{prefix}{}/", baml_db::BAML_SRC_DIR);
    if !tree.keys().any(|path| path.starts_with(&source_prefix)) {
        return Ok(all(format!(
            "`{}/` does not exist at `{rev}`",
            baml_db::BAML_SRC_DIR
        )));
    }

    let added: std::collections::BTreeSet<&str> = changes
        .iter()
        .filter(|(_, change)| **change == Change::Added)
        .map(|(path, _)| path.as_str())
        .collect();
    let mut base: BTreeMap<PathBuf, String> = BTreeMap::new();
    let mut changed = false;
    let mut wanted: Vec<(PathBuf, String, Option<&str>)> = Vec::new();
    for (absolute, text) in &head {
        let Ok(rel) = absolute.strip_prefix(top) else {
            return Ok(all(format!(
                "`{}` is loaded from outside the repository",
                absolute.display()
            )));
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        match tree.get(&rel) {
            Some(entry) if entry.kind == "blob" && entry.mode != "120000" => {
                wanted.push((absolute.clone(), rel, Some(*text)));
            }
            Some(_) => {
                return Ok(all(format!(
                    "`{rel}` is loaded but is not a file at `{rev}`"
                )));
            }
            None if added.contains(rel.as_str()) => changed = true,
            None => {
                return Ok(all(format!(
                    "`{rel}` is loaded, but git does not track it or report it as new"
                )));
            }
        }
        base.insert(absolute.clone(), (*text).to_string());
    }
    for (rel, entry) in &tree {
        if rel.ends_with(".baml") && rel.starts_with(&source_prefix) && entry.kind == "blob" {
            let absolute = top.join(rel);
            if std::fs::symlink_metadata(&absolute).is_err() {
                wanted.push((absolute, rel.clone(), None));
            }
        }
    }
    if let Some((_, rel, _)) = wanted.iter().find(|(_, rel, _)| rel.contains('\n')) {
        return Ok(all(format!(
            "`{}` has a newline in its name",
            rel.escape_debug()
        )));
    }
    let blobs = git_blobs(top, commit, wanted.iter().map(|(_, rel, _)| rel.as_str()))?;
    for ((absolute, rel, loaded), blob) in wanted.into_iter().zip(blobs) {
        let Some(blob) = blob else {
            return Ok(all(format!("`{rel}` is missing from `{rev}`")));
        };
        if loaded.is_some_and(|text| text.as_bytes() == blob.as_slice()) {
            continue;
        }
        let Ok(text) = String::from_utf8(blob) else {
            return Ok(all(format!("`{rel}` is not UTF-8 at `{rev}`")));
        };
        changed = true;
        base.insert(absolute, text);
    }
    for absolute in head.keys() {
        if !base.contains_key(absolute) {
            changed = true;
        }
    }
    base.retain(|absolute, _| {
        absolute
            .strip_prefix(top)
            .map(|rel| !added.contains(rel.to_string_lossy().replace('\\', "/").as_str()))
            .unwrap_or(true)
    });

    let (mut db, package) = build_db_from_sources(resolved)?;
    baml_db::prime_inference_parallel(&db);
    let head_snapshot = ImpactGraph::build(&db, package).snapshot();
    if !changed {
        return Ok(baml_test_impact::select(
            &head_snapshot,
            &head_snapshot,
            assumptions,
        ));
    }
    if let Err(invalid) = db.set_root_files(
        package,
        base.iter()
            .map(|(path, text)| (path.as_path(), text.as_str())),
    ) {
        return Ok(all(format!("{invalid} at `{rev}`")));
    }
    if baml_db::CheckedWorld::collect(&db, package).is_err() {
        return Ok(all(format!("the project does not compile at `{rev}`")));
    }
    let base_snapshot = ImpactGraph::build(&db, package).snapshot();
    Ok(baml_test_impact::select(
        &base_snapshot,
        &head_snapshot,
        assumptions,
    ))
}

fn is_cli_output(root: &Path, file: &Path) -> bool {
    let telemetry_dir = crate::project_load::baml_home(root).join(".baml/btel");
    file.starts_with(telemetry_dir.join("recordings"))
        || file.starts_with(telemetry_dir.join("cas"))
        || file.strip_prefix(&telemetry_dir).is_ok_and(|file| {
            matches!(
                file.to_str(),
                Some(
                    "query.sqlite"
                        | "query.sqlite-wal"
                        | "query.sqlite-shm"
                        | "query.sqlite-journal"
                )
            )
        })
}

fn changed_dependency(
    resolved: &ResolvedProject,
    root: &Path,
    top: &Path,
    commit: &str,
) -> Result<Option<String>> {
    let mut paths = Vec::new();
    for dependency in &resolved.dependencies {
        let folder = dunce_canonical(&dependency.root)?;
        if !folder.starts_with(top) {
            return Ok(Some(format!(
                "the dependency `{}` is outside the repository",
                dependency.name
            )));
        }
        paths.push(folder);
    }
    if let Some(workspace) = &resolved.workspace {
        let manifest = dunce_canonical(workspace)?.join(baml_db::BAML_WORKSPACE_TOML);
        if !manifest.starts_with(top) {
            return Ok(Some(format!(
                "`{}` is outside the repository",
                baml_db::BAML_WORKSPACE_TOML
            )));
        }
        paths.push(manifest);
    }
    if paths.is_empty() {
        return Ok(None);
    }
    let pathspecs: Vec<String> = paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    let list = |args: &[&str]| -> Result<Vec<String>> {
        let args: Vec<&str> = args
            .iter()
            .copied()
            .chain(pathspecs.iter().map(String::as_str))
            .collect();
        git(top, &args)?
            .split(|&b| b == 0)
            .filter(|path| !path.is_empty())
            .map(|path| String::from_utf8(path.to_vec()).context("git printed a non-UTF-8 path"))
            .collect()
    };
    let mut changed = list(&[
        "--literal-pathspecs",
        "diff",
        "--name-only",
        "--no-renames",
        "-z",
        commit,
        "--",
    ])?;
    changed.extend(
        list(&[
            "--literal-pathspecs",
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
        ])?
        .into_iter()
        .filter(|path| {
            let absolute = top.join(path);
            !paths.iter().any(|folder| is_cli_output(folder, &absolute))
        }),
    );
    if let Some(path) = changed.first() {
        return Ok(Some(format!(
            "`{path}` changed, in a package this one uses"
        )));
    }
    let loaded = || {
        resolved
            .dependencies
            .iter()
            .flat_map(|dependency| &dependency.files)
    };
    let before = files_at(root, commit, loaded().map(|(path, _)| path.clone()))?;
    Ok(loaded()
        .find(|(path, text)| before.get(path).and_then(Option::as_ref) != Some(text))
        .map(|(path, _)| format!("`{}` changed, in a package this one uses", path.display())))
}

fn changed_ancestor_attributes(root: &Path, top: &Path, commit: &str) -> Result<Option<String>> {
    let paths: Vec<_> = root
        .ancestors()
        .skip(1)
        .map_while(|dir| dir.strip_prefix(top).ok())
        .map(|dir| {
            dir.join(".gitattributes")
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    if paths.is_empty() {
        return Ok(None);
    }
    if let Some(path) = paths.iter().find(|path| path.contains('\n')) {
        return Ok(Some(format!(
            "`{}` has a newline in its name",
            path.escape_debug()
        )));
    }
    let base = git_blobs(top, commit, paths.iter().map(String::as_str))?;
    for (path, base) in paths.into_iter().zip(base) {
        let absolute = top.join(&path);
        let current = match std::fs::symlink_metadata(&absolute) {
            Ok(meta) if meta.is_file() => Some(std::fs::read(&absolute)?),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => return Err(err.into()),
            Ok(_) => return Ok(Some(format!("`{path}` is not a regular file"))),
        };
        let unchanged = match (current.as_deref(), base.as_deref()) {
            (Some(current), Some(base)) => attribute_lines(current).eq(attribute_lines(base)),
            (None, None) => true,
            _ => false,
        };
        if !unchanged {
            return Ok(Some(format!(
                "`{path}` changed the project's Git attributes"
            )));
        }
    }
    Ok(None)
}

fn attribute_lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split_inclusive(|&byte| byte == b'\n').map(|line| {
        line.strip_suffix(b"\r\n")
            .or_else(|| line.strip_suffix(b"\n"))
            .unwrap_or(line)
    })
}

fn hidden_edits(
    top: &Path,
    pathspec: &str,
    commit: &str,
    loaded: &BTreeMap<PathBuf, &str>,
    changes: &BTreeMap<String, Change>,
) -> Result<Option<String>> {
    let listing = git(
        top,
        &[
            "--literal-pathspecs",
            "ls-files",
            "-v",
            "-z",
            "--",
            pathspec,
        ],
    )?;
    let mut paths = Vec::new();
    for entry in listing.split(|&b| b == 0).filter(|e| !e.is_empty()) {
        let Some((&tag, rest)) = entry.split_first() else {
            continue;
        };
        let path = String::from_utf8_lossy(rest.strip_prefix(b" ").unwrap_or(rest)).into_owned();
        let absolute = top.join(&path);
        if loaded.contains_key(&absolute) || changes.contains_key(&path) {
            continue;
        }
        if tag.is_ascii_lowercase() || tag == b'S' {
            return Ok(Some(format!(
                "`{path}` is marked assume-unchanged or skip-worktree, so git does not report its edits"
            )));
        }
        paths.push(path);
    }
    if paths.is_empty() {
        return Ok(None);
    }
    let autocrlf = git_command(top)
        .args(["config", "--get", "core.autocrlf"])
        .output()?;
    let normalizes_text = match autocrlf.status.code() {
        Some(0) => matches!(
            String::from_utf8_lossy(&autocrlf.stdout)
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "true" | "yes" | "on" | "1" | "input"
        ),
        Some(1) => false,
        _ => bail!("`git config --get core.autocrlf` failed"),
    };
    let mut child = git_command(top)
        .args([
            "check-attr",
            "-z",
            "--stdin",
            "filter",
            "ident",
            "text",
            "eol",
            "working-tree-encoding",
            "crlf",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("could not run git")?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let writer = std::thread::spawn(move || -> std::io::Result<()> {
        for path in paths {
            stdin.write_all(path.as_bytes())?;
            stdin.write_all(&[0])?;
        }
        Ok(())
    });
    let mut output = Vec::new();
    child
        .stdout
        .take()
        .expect("piped stdout")
        .read_to_end(&mut output)?;
    writer
        .join()
        .map_err(|_| anyhow!("the git writer thread panicked"))??;
    if !child.wait()?.success() {
        bail!("`git check-attr` failed");
    }
    let fields: Vec<&[u8]> = output.split(|&b| b == 0).collect();
    let mut converted = std::collections::BTreeSet::new();
    for triple in fields.chunks(3) {
        let [path, attribute, value] = triple else {
            continue;
        };
        let active = !matches!(*value, b"unspecified" | b"unset");
        if active && matches!(*attribute, b"filter" | b"ident") {
            return Ok(Some(format!(
                "`{}` has the git attribute `{}`, so git compares converted content",
                String::from_utf8_lossy(path),
                String::from_utf8_lossy(attribute)
            )));
        }
        if active || (*attribute == b"text" && *value == b"unspecified" && normalizes_text) {
            converted.insert(std::str::from_utf8(path).context("git printed a non-UTF-8 path")?);
        }
    }
    for path in converted {
        if !matches_base_checkout(top, commit, path)? {
            return Ok(Some(format!(
                "`{path}` differs byte for byte despite Git's text conversion"
            )));
        }
    }
    Ok(None)
}

fn matches_base_checkout(top: &Path, commit: &str, path: &str) -> Result<bool> {
    let path_on_disk = top.join(path);
    if !std::fs::symlink_metadata(&path_on_disk).is_ok_and(|meta| meta.is_file()) {
        return Ok(false);
    }
    let mut file = std::fs::File::open(path_on_disk)?;
    let mut child = git_command(top)
        .args(["cat-file", "--filters", &format!("{commit}:{path}")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("could not run git cat-file")?;
    let mut expected = child.stdout.take().expect("piped stdout");
    let mut checkout = [0; 8192];
    let mut worktree = [0; 8192];
    let result = (|| -> std::io::Result<bool> {
        loop {
            let n = expected.read(&mut checkout)?;
            if n == 0 {
                return Ok(file.read(&mut worktree[..1])? == 0);
            }
            if let Err(err) = file.read_exact(&mut worktree[..n]) {
                return if err.kind() == std::io::ErrorKind::UnexpectedEof {
                    Ok(false)
                } else {
                    Err(err)
                };
            }
            if checkout[..n] != worktree[..n] {
                return Ok(false);
            }
        }
    })();
    drop(expected);
    if !matches!(result, Ok(true)) {
        let _ = child.kill();
    }
    let status = child.wait()?;
    Ok(result? && status.success())
}

struct TreeEntry {
    mode: String,
    kind: String,
}

fn git_tree(top: &Path, commit: &str, project: &str) -> Result<BTreeMap<String, TreeEntry>> {
    let mut args = vec!["ls-tree", "-r", "-z", "--full-tree", commit];
    if !project.is_empty() {
        args.extend(["--", project]);
    }
    let listing = git(top, &args)?;
    let mut tree = BTreeMap::new();
    for entry in listing.split(|&b| b == 0).filter(|e| !e.is_empty()) {
        let entry = String::from_utf8(entry.to_vec()).context("git printed a non-UTF-8 path")?;
        let (meta, path) = entry
            .split_once('\t')
            .ok_or_else(|| anyhow!("unexpected `git ls-tree` output: {entry}"))?;
        let mut parts = meta.split(' ');
        let (Some(mode), Some(kind)) = (parts.next(), parts.next()) else {
            bail!("unexpected `git ls-tree` output: {entry}");
        };
        tree.insert(
            path.to_string(),
            TreeEntry {
                mode: mode.to_string(),
                kind: kind.to_string(),
            },
        );
    }
    Ok(tree)
}

fn all(reason: String) -> Selection {
    Selection::All {
        reasons: vec![reason],
    }
}

fn dunce_canonical(path: &Path) -> Result<PathBuf> {
    let canonical = std::fs::canonicalize(path)
        .with_context(|| format!("could not resolve {}", path.display()))?;
    #[cfg(windows)]
    {
        let text = canonical.to_string_lossy();
        if let Some(stripped) = text.strip_prefix(r"\\?\") {
            return Ok(PathBuf::from(stripped));
        }
    }
    Ok(canonical)
}

const GIT_LOCAL_ENV_VARS: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_INTERNAL_SUPER_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
];

fn git_command(dir: &Path) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir);
    for var in GIT_LOCAL_ENV_VARS {
        command.env_remove(var);
    }
    command
}

fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = git_command(dir)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .context("could not run git")?;
    if !output.status.success() && !(args.contains(&"--quiet") && output.stderr.is_empty()) {
        bail!(
            "`git {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(output.stdout)
}

fn git_blobs<'a>(
    top: &Path,
    commit: &str,
    paths: impl Iterator<Item = &'a str>,
) -> Result<Vec<Option<Vec<u8>>>> {
    let requests: Vec<String> = paths.map(|path| format!("{commit}:{path}\n")).collect();
    let expected = requests.len();
    if requests.is_empty() {
        return Ok(Vec::new());
    }
    let mut child = git_command(top)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("could not run git")?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let writer = std::thread::spawn(move || -> std::io::Result<()> {
        for request in requests {
            stdin.write_all(request.as_bytes())?;
        }
        Ok(())
    });
    let mut stdout = BufReader::new(child.stdout.take().expect("piped stdout"));
    let mut blobs = Vec::new();
    let mut header = String::new();
    loop {
        header.clear();
        if stdout.read_line(&mut header)? == 0 {
            break;
        }
        let header = header.trim_end();
        if header.ends_with(" missing") || header.ends_with(" ambiguous") {
            blobs.push(None);
            continue;
        }
        let mut parts = header.split(' ');
        let (_oid, kind, size) = (parts.next(), parts.next(), parts.next());
        let size: usize = size
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| anyhow!("unexpected `git cat-file` output: {header}"))?;
        let mut blob = vec![0; size];
        stdout.read_exact(&mut blob)?;
        let mut newline = [0; 1];
        stdout.read_exact(&mut newline)?;
        blobs.push((kind == Some("blob")).then_some(blob));
    }
    writer
        .join()
        .map_err(|_| anyhow!("the git writer thread panicked"))??;
    let status = child.wait()?;
    if !status.success() || blobs.len() != expected {
        bail!("`git cat-file --batch` failed");
    }
    Ok(blobs)
}
