//! Anonymous CLI telemetry. What is collected and why is in `TELEMETRY.md` at
//! the root of the repository; a new field needs a bullet there too.
//!
//! Each invocation records one event. [`record_invocation`] writes its whole
//! PostHog request to a file in `<baml_home>/telemetry/` and starts a detached
//! `baml __flush-telemetry`, which sends every file that is ready:
//!
//! ```text
//! live_<pid>_<random>.jsonl      being written
//! sealed_<pid>_<random>.jsonl    ready; any sender may claim it by renaming it
//! sending_<pid>_sealed_...       claimed; deleted once sent, else sealed again
//! ```
//!
//! The names are shared with older CLIs, which may use the same directory.
//!
//! - A command never waits for the network and never fails because of telemetry.
//! - `DO_NOT_TRACK` and `enabled = false` in `telemetry.toml` stop recording and
//!   delete what is queued. A setting that cannot be read counts as opted out.
//! - An event that could not be sent for a day is dropped. So is a `live_` file
//!   whose command was killed: it is never sent, since it may be incomplete.

use std::{
    ffi::OsStr,
    fs,
    io::{self, IsTerminal, Write as _},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The disclosure and opt-out docs. Redirects to `TELEMETRY.md`.
pub(crate) const TELEMETRY_URL: &str = "https://boundaryml.com/telemetry";

/// PostHog's public, write-only project key. Blank it to build a CLI without
/// telemetry.
const POSTHOG_API_KEY: &str = "phc_zgLi9FbzjkLLX6vDsUUixBnDsW6GbN93ohcdboSXSpGy";
const POSTHOG_HOST: &str = "https://us.i.posthog.com";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);

/// Queued files older than this are deleted unsent.
const STALE_AGE: Duration = Duration::from_secs(24 * 60 * 60);

const SCHEMA_VERSION: u32 = 1;

/// `<baml_home>/telemetry.toml`. Every field may be missing: a file holding only
/// `enabled = false` is an opt-out.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Config {
    schema_version: u32,
    enabled: bool,
    /// When the first-run notice was shown, in Unix milliseconds; 0 is never.
    notified_at: u64,
    /// Random; sent with every event.
    anonymous_id: String,
    /// Random; never sent. Makes the hash of the project path irreversible.
    salt: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            enabled: true,
            notified_at: 0,
            anonymous_id: String::new(),
            salt: String::new(),
        }
    }
}

pub(crate) fn config_path() -> PathBuf {
    config_path_in(&baml_release::baml_home())
}

fn config_path_in(home: &Path) -> PathBuf {
    home.join("telemetry.toml")
}

fn queue_dir(home: &Path) -> PathBuf {
    home.join("telemetry")
}

/// Whether this invocation may record: no `DO_NOT_TRACK`, no saved opt-out.
pub(crate) fn is_enabled() -> bool {
    enabled_config(&baml_release::baml_home()).is_some()
}

/// Save the preference. Opting out also deletes what is queued.
pub(crate) fn set_enabled(enabled: bool) -> io::Result<()> {
    set_enabled_in(&baml_release::baml_home(), enabled)
}

fn set_enabled_in(home: &Path, enabled: bool) -> io::Result<()> {
    // An explicit choice also replaces a file that cannot be parsed.
    update_config(home, |current| {
        Ok(Config {
            enabled,
            ..current.unwrap_or_default()
        })
    })?;
    if !enabled {
        purge(&queue_dir(home));
    }
    Ok(())
}

/// Record that `command`, a subcommand's name, was invoked, and start sending
/// it. Shows the first-run notice if it is due.
pub(crate) fn record_invocation(command: &str) {
    let home = baml_release::baml_home();
    if record(&home, command) {
        spawn_sender();
    }
}

/// `baml __flush-telemetry`: send what is queued, or delete it if the user has
/// opted out since.
pub(crate) fn run_sender() {
    let home = baml_release::baml_home();
    let queue = queue_dir(&home);
    if enabled_config(&home).is_some() {
        send_queued(&queue, POSTHOG_HOST);
    } else {
        purge(&queue);
    }
}

fn record(home: &Path, command: &str) -> bool {
    let queue = queue_dir(home);
    let config = enabled_config(home).and_then(|config| notify_once(home, config));
    let Some(config) = config else {
        purge(&queue);
        return false;
    };
    enqueue(&queue, &request(command, &config)).is_ok()
}

// ── Preference and identity ──────────────────────────────────────────────────

/// The saved config, with an identity, unless the user has opted out.
fn enabled_config(home: &Path) -> Option<Config> {
    let do_not_track = baml_env::bool_var("DO_NOT_TRACK").unwrap_or(Some(true));
    if do_not_track == Some(true) || POSTHOG_API_KEY.trim().is_empty() {
        return None;
    }
    load_config(home).filter(|config| config.enabled)
}

/// The saved config, creating it, or the identity it lacks, if telemetry is on.
/// `None` if there is a file that cannot be read: it may hold an opt-out, so it
/// is left alone.
fn load_config(home: &Path) -> Option<Config> {
    let saved = {
        // Windows refuses to open a file that is being replaced.
        let lock = open_lock(home).ok()?;
        lock.lock_shared().ok()?;
        read_config(&config_path_in(home)).ok()?
    };
    match saved {
        Some(config)
            if !config.enabled || !(config.anonymous_id.is_empty() || config.salt.is_empty()) =>
        {
            Some(config)
        }
        _ => update_config(home, |current| current).ok(),
    }
}

/// The file whose lock guards the config: shared to read it, exclusive to
/// replace it.
fn open_lock(home: &Path) -> io::Result<fs::File> {
    fs::create_dir_all(home)?;
    fs::File::create(home.join("telemetry.lock"))
}

/// `None` when there is no file. An empty file is an error: older CLIs truncate
/// the file before they write it.
fn read_config(path: &Path) -> io::Result<Option<Config>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if contents.trim().is_empty() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    toml::from_str(&contents)
        .map(Some)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// Apply `change` to the config on disk and save the result, minting whatever
/// identity it lacks. Writers take turns, and readers see the old file or the
/// new one, never part of one.
fn update_config(
    home: &Path,
    change: impl FnOnce(io::Result<Config>) -> io::Result<Config>,
) -> io::Result<Config> {
    let lock = open_lock(home)?;
    lock.lock()?;

    let path = config_path_in(home);
    let mut config = change(read_config(&path).map(Option::unwrap_or_default))?;
    // Where CLIs kept the ID before `telemetry.toml`.
    let legacy_path = home.join("telemetry_id");
    let mut adopted_legacy = false;
    if config.anonymous_id.is_empty() {
        let legacy = fs::read_to_string(&legacy_path).unwrap_or_default();
        adopted_legacy = !legacy.trim().is_empty();
        config.anonymous_id = if adopted_legacy {
            legacy.trim().to_owned()
        } else {
            random_id()
        };
    }
    if config.salt.is_empty() {
        config.salt = random_hex();
    }

    let serialized = toml::to_string_pretty(&config).map_err(io::Error::other)?;
    // Write through a symlink, such as one into a dotfiles repository.
    let target = fs::canonicalize(&path)
        .or_else(|_| fs::read_link(&path).map(|missing| home.join(missing)))
        .unwrap_or(path);
    let mut file = tempfile::NamedTempFile::new_in(target.parent().unwrap_or(home))?;
    file.write_all(serialized.as_bytes())?;
    file.persist(&target)?;
    if adopted_legacy {
        let _ = fs::remove_file(legacy_path);
    }
    Ok(config)
}

/// Show the first-run notice if it is due. Scripts and CI never see it. `None`
/// if the user has opted out in the meantime.
fn notify_once(home: &Path, config: Config) -> Option<Config> {
    if config.notified_at != 0 || !io::stderr().is_terminal() || baml_env::is_ci() {
        return Some(config);
    }
    print_notice();
    mark_notified(home)
}

#[allow(clippy::print_stderr)] // The notice is addressed to the person at the terminal.
fn print_notice() {
    let painter = crate::paint::Painter::stderr();
    eprintln!(
        "\n{} BAML now collects completely anonymous CLI usage telemetry.\n\
         This is how a small team like ours decides what to build next.\n\
         Learn more, including how to opt out, at:\n\
         {}\n",
        painter.accent("Attention:"),
        painter.url(TELEMETRY_URL)
    );
}

fn mark_notified(home: &Path) -> Option<Config> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(1, |since| since.as_millis() as u64);
    update_config(home, |current| {
        Ok(Config {
            notified_at: now,
            ..current?
        })
    })
    .ok()
    .filter(|config| config.enabled)
}

// ── The event ────────────────────────────────────────────────────────────────

/// The PostHog `capture` request for one invocation. Coarse fields only: never
/// arguments, paths or file contents.
fn request(command: &str, config: &Config) -> Value {
    let is_ci = baml_env::is_ci();
    json!({
        "api_key": POSTHOG_API_KEY.trim(),
        "event": "cli_invocation",
        "distinct_id": config.anonymous_id,
        "properties": {
            // Do not create a PostHog person for the ID.
            "$process_person_profile": false,
            "$session_id": random_id(),
            "project_id": project_id(&config.salt),
            "system_platform": std::env::consts::OS,
            "system_architecture": std::env::consts::ARCH,
            "cpu_count": std::thread::available_parallelism().map_or(0, usize::from),
            "is_docker": is_docker(),
            "is_wsl": is_wsl(),
            "is_ci": is_ci,
            "ci_name": baml_env::raw_var("CI").filter(|name| !name.is_empty()),
            "cli_version": baml_version::CANONICAL_VERSION,
            "channel": baml_version::CHANNEL,
            "command": command,
            "environment": "production",
            // Started by an editor or CI rather than a person.
            "robot": u8::from(command == "lsp" || is_ci),
        },
    })
}

/// Tells one user's projects apart without saying where they are.
fn project_id(salt: &str) -> String {
    let cwd = std::env::current_dir();
    let root = cwd.as_deref().map_or(OsStr::new("unknown"), |cwd| {
        repository_root(cwd).as_os_str()
    });
    let mut hasher = Sha256::new();
    hasher.update(salt.as_bytes());
    hasher.update(root.as_encoded_bytes());
    hex::encode(hasher.finalize())
}

/// The closest folder with a `.git`, or `dir` outside a repository.
fn repository_root(dir: &Path) -> &Path {
    dir.ancestors()
        .find(|ancestor| ancestor.join(".git").exists())
        .unwrap_or(dir)
}

fn is_docker() -> bool {
    Path::new("/.dockerenv").exists()
        || fs::read_to_string("/proc/1/cgroup")
            .is_ok_and(|cgroup| cgroup.contains("docker") || cgroup.contains("containerd"))
}

fn is_wsl() -> bool {
    fs::read_to_string("/proc/version").is_ok_and(|version| {
        let version = version.to_ascii_lowercase();
        version.contains("microsoft") || version.contains("wsl")
    })
}

fn random_hex() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

fn random_id() -> String {
    random_hex() + &random_hex()
}

// ── The queue ────────────────────────────────────────────────────────────────

fn enqueue(queue: &Path, request: &Value) -> io::Result<()> {
    fs::create_dir_all(queue)?;
    let name = format!("{}_{}.jsonl", std::process::id(), &random_hex()[..8]);
    let live = queue.join(format!("live_{name}"));
    fs::write(&live, format!("{request}\n"))?;
    fs::rename(live, queue.join(format!("sealed_{name}")))
}

/// Start the sender in its own process group, so that it outlives this process
/// and does not get the terminal's Ctrl-C. If it cannot start, the next
/// invocation's sender takes over.
fn spawn_sender() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut command = Command::new(exe);
    command
        .arg("__flush-telemetry")
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    #[cfg(windows)]
    {
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(
            &mut command,
            DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW,
        );
    }
    let _ = command.spawn();
}

/// Send every sealed file no other sender has claimed. Stops when the host
/// cannot be reached, since the rest would fail the same way.
fn send_queued(queue: &Path, host: &str) {
    for file in queued(queue) {
        if is_stale(&file) {
            let _ = fs::remove_file(file);
        }
    }
    let Ok(client) = Client::builder().timeout(REQUEST_TIMEOUT).build() else {
        return;
    };
    for sealed in queued(queue) {
        let Some(name) = sealed.file_name().and_then(OsStr::to_str) else {
            continue;
        };
        if !name.starts_with("sealed_") {
            continue;
        }
        let claimed = queue.join(format!("sending_{}_{name}", std::process::id()));
        if fs::rename(&sealed, &claimed).is_err() {
            continue;
        }
        let sent = send(&client, host, &claimed);
        if matches!(sent, Ok(true)) {
            let _ = fs::remove_file(claimed);
        } else {
            let _ = fs::rename(claimed, &sealed);
        }
        if sent.is_err() {
            return;
        }
    }
}

/// Post each request in `file`; older CLIs queue several in one. `Ok(false)` if
/// the host refused one, an error if it could not be reached. A file or line
/// that cannot be read is given up on.
fn send(client: &Client, host: &str, file: &Path) -> reqwest::Result<bool> {
    let contents = fs::read_to_string(file).unwrap_or_default();
    let requests = contents
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok());
    for request in requests {
        let response = client
            .post(format!("{host}/capture/"))
            .json(&request)
            .send()?;
        if !response.status().is_success() {
            return Ok(false);
        }
    }
    Ok(true)
}

fn purge(queue: &Path) {
    for file in queued(queue) {
        let _ = fs::remove_file(file);
    }
}

/// The queue's files, in any state.
fn queued(queue: &Path) -> Vec<PathBuf> {
    fs::read_dir(queue)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect()
}

fn is_stale(file: &Path) -> bool {
    fs::metadata(file)
        .and_then(|metadata| metadata.modified())
        .is_ok_and(|modified| modified.elapsed().is_ok_and(|age| age > STALE_AGE))
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead as _, BufReader, Read as _},
        net::TcpListener,
    };

    use super::*;

    fn write_config(home: &Path, contents: &str) {
        fs::write(config_path_in(home), contents).unwrap();
    }

    fn saved_config(home: &Path) -> Config {
        read_config(&config_path_in(home)).unwrap().unwrap()
    }

    fn queued_names(home: &Path) -> Vec<String> {
        let mut names: Vec<String> = queued(&queue_dir(home))
            .iter()
            .map(|file| file.file_name().unwrap().to_str().unwrap().to_owned())
            .collect();
        names.sort();
        names
    }

    /// Accepts requests until the test ends, answering each with `status`.
    /// Returns the URL and the bodies received.
    fn host(status: &'static str) -> (String, std::sync::mpsc::Receiver<Value>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (received, bodies) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut reader = BufReader::new(stream.unwrap());
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let _ = received.send(serde_json::from_slice(&body).unwrap());
                write!(
                    reader.get_mut(),
                    "HTTP/1.1 {status}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                )
                .unwrap();
            }
        });
        (url, bodies)
    }

    #[test]
    fn a_fresh_install_mints_an_identity_and_keeps_it() {
        let home = tempfile::tempdir().unwrap();
        let first = load_config(home.path()).unwrap();
        assert!(first.enabled);
        assert_eq!(first.schema_version, SCHEMA_VERSION);
        assert_eq!(first.notified_at, 0);
        assert_eq!(first.anonymous_id.len(), 64);
        assert_eq!(first.salt.len(), 32);

        let second = load_config(home.path()).unwrap();
        assert_eq!(second.anonymous_id, first.anonymous_id);
        assert_eq!(second.salt, first.salt);
    }

    /// `notified_at` stays 0, so these users still see the notice.
    #[test]
    fn a_legacy_id_is_adopted_and_its_file_removed() {
        let home = tempfile::tempdir().unwrap();
        let legacy = home.path().join("telemetry_id");
        fs::write(&legacy, "abc123def456\n").unwrap();

        let config = load_config(home.path()).unwrap();
        assert_eq!(config.anonymous_id, "abc123def456");
        assert_eq!(config.notified_at, 0);
        assert!(!legacy.exists());
        assert_eq!(saved_config(home.path()).anonymous_id, "abc123def456");
    }

    /// A file holding only the opt-out is an opt-out, and is left as written.
    #[test]
    fn an_opt_out_without_an_identity_is_kept() {
        let home = tempfile::tempdir().unwrap();
        write_config(home.path(), "enabled = false\n");

        assert!(!load_config(home.path()).unwrap().enabled);
        assert_eq!(
            fs::read_to_string(config_path_in(home.path())).unwrap(),
            "enabled = false\n"
        );
    }

    #[test]
    fn a_missing_salt_does_not_replace_the_rest() {
        let home = tempfile::tempdir().unwrap();
        write_config(home.path(), "anonymous_id = \"abc\"\nnotified_at = 7\n");

        let config = load_config(home.path()).unwrap();
        assert_eq!(config.anonymous_id, "abc");
        assert_eq!(config.notified_at, 7);
        assert_eq!(config.salt.len(), 32);
        assert_eq!(saved_config(home.path()).salt, config.salt);
    }

    /// The file may hold an opt-out. An empty one is an older CLI's write in
    /// progress.
    #[test]
    fn an_unreadable_config_disables_telemetry_and_is_left_alone() {
        let home = tempfile::tempdir().unwrap();
        for contents in ["", "enabled = false\nsalt = ", "enabled = \"no\"\n"] {
            write_config(home.path(), contents);
            assert!(load_config(home.path()).is_none(), "{contents:?}");
            assert_eq!(
                fs::read_to_string(config_path_in(home.path())).unwrap(),
                contents
            );
        }
        set_enabled_in(home.path(), false).unwrap();
        assert!(!saved_config(home.path()).enabled);
    }

    #[test]
    fn concurrent_commands_keep_the_identity_and_the_opt_out() {
        for _ in 0..20 {
            let home = tempfile::tempdir().unwrap();
            let home = home.path();
            let ids: Vec<String> = std::thread::scope(|scope| {
                let commands: Vec<_> = (0..6)
                    .map(|_| {
                        scope.spawn(move || {
                            let id = load_config(home).unwrap().anonymous_id;
                            set_enabled_in(home, false).unwrap();
                            id
                        })
                    })
                    .collect();
                commands.into_iter().map(|c| c.join().unwrap()).collect()
            });
            let saved = saved_config(home);
            assert!(!saved.enabled);
            assert_eq!(ids, vec![saved.anonymous_id; 6]);
        }
    }

    #[test]
    fn the_notice_does_not_undo_an_opt_out() {
        let home = tempfile::tempdir().unwrap();
        load_config(home.path()).unwrap();
        set_enabled_in(home.path(), false).unwrap();

        assert!(mark_notified(home.path()).is_none());
        let saved = saved_config(home.path());
        assert!(!saved.enabled);
        assert_ne!(saved.notified_at, 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_config_stays_a_symlink() {
        let home = tempfile::tempdir().unwrap();
        let dotfiles = tempfile::tempdir().unwrap();
        let target = dotfiles.path().join("telemetry.toml");
        std::os::unix::fs::symlink(&target, config_path_in(home.path())).unwrap();

        // The first write creates the file the link names, the second replaces it.
        for enabled in [true, false] {
            set_enabled_in(home.path(), enabled).unwrap();
            assert!(config_path_in(home.path()).is_symlink());
            assert_eq!(read_config(&target).unwrap().unwrap().enabled, enabled);
        }
    }

    /// The fields `TELEMETRY.md` discloses, and no others.
    #[test]
    fn a_request_has_only_the_documented_fields() {
        let config = Config {
            anonymous_id: "id".into(),
            salt: "secret-salt".into(),
            ..Config::default()
        };
        let request = request("lsp", &config);
        assert_eq!(request["event"], "cli_invocation");
        assert_eq!(request["distinct_id"], "id");
        let properties = request["properties"].as_object().unwrap();
        assert_eq!(properties["command"], "lsp");
        assert_eq!(properties["robot"], 1);
        assert_eq!(properties["project_id"].as_str().unwrap().len(), 64);
        let mut names: Vec<&str> = properties.keys().map(String::as_str).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "$process_person_profile",
                "$session_id",
                "channel",
                "ci_name",
                "cli_version",
                "command",
                "cpu_count",
                "environment",
                "is_ci",
                "is_docker",
                "is_wsl",
                "project_id",
                "robot",
                "system_architecture",
                "system_platform",
            ]
        );
        assert!(!request.to_string().contains("secret-salt"));
    }

    #[test]
    fn a_project_is_its_repository() {
        let temp = tempfile::tempdir().unwrap();
        let repository = temp.path().join("repo");
        let nested = repository.join("a/b");
        fs::create_dir_all(&nested).unwrap();
        fs::create_dir(repository.join(".git")).unwrap();
        assert_eq!(repository_root(&nested), repository);
    }

    #[test]
    fn a_queued_request_is_sent_once_and_deleted() {
        let home = tempfile::tempdir().unwrap();
        let queue = queue_dir(home.path());
        enqueue(&queue, &json!({"event": "a"})).unwrap();
        let names = queued_names(home.path());
        assert!(
            matches!(names.as_slice(), [name] if name.starts_with("sealed_")),
            "{names:?}"
        );
        // An older CLI's file: several requests, one of them torn.
        fs::write(
            queue.join("sealed_1_old.jsonl"),
            "{\"event\":\"b\"}\n{\"event\":\"c\"}\n{\"eve",
        )
        .unwrap();
        // Another process is still writing this one.
        fs::write(queue.join("live_2_old.jsonl"), "{\"event\":\"d\"}\n").unwrap();

        let (url, bodies) = host("200 OK");
        send_queued(&queue, &url);
        let mut events: Vec<String> = bodies.try_iter().map(|b| b["event"].to_string()).collect();
        events.sort();
        assert_eq!(events, ["\"a\"", "\"b\"", "\"c\""]);
        assert_eq!(queued_names(home.path()), ["live_2_old.jsonl"]);
    }

    #[test]
    fn a_refused_request_is_kept_and_does_not_block_the_others() {
        let home = tempfile::tempdir().unwrap();
        let queue = queue_dir(home.path());
        for _ in 0..3 {
            enqueue(&queue, &json!({"event": "a"})).unwrap();
        }
        let before = queued_names(home.path());
        let (url, bodies) = host("503 Service Unavailable");
        send_queued(&queue, &url);
        assert_eq!(bodies.try_iter().count(), 3);
        assert_eq!(queued_names(home.path()), before);
    }

    /// With a blocked host each attempt costs the full timeout, so a backlog
    /// must not be tried file by file.
    #[test]
    fn an_unreachable_host_ends_the_attempt_and_keeps_the_backlog() {
        let home = tempfile::tempdir().unwrap();
        let queue = queue_dir(home.path());
        for _ in 0..5 {
            enqueue(&queue, &json!({"event": "a"})).unwrap();
        }
        let before = queued_names(home.path());

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let connections = std::thread::spawn(move || {
            listener
                .incoming()
                .map_while(|stream| {
                    let mut first = [0];
                    let read = stream.unwrap().read(&mut first).unwrap();
                    // An empty connection is the test saying it is done.
                    (read > 0).then_some(())
                })
                .count()
        });
        send_queued(&queue, &url);
        drop(std::net::TcpStream::connect(url.trim_start_matches("http://")).unwrap());
        assert_eq!(connections.join().unwrap(), 1);
        assert_eq!(queued_names(home.path()), before);
    }

    #[test]
    fn stale_files_are_deleted_unsent() {
        let home = tempfile::tempdir().unwrap();
        let queue = queue_dir(home.path());
        enqueue(&queue, &json!({"event": "a"})).unwrap();
        let [file] = queued(&queue).try_into().unwrap();
        fs::File::options()
            .write(true)
            .open(file)
            .unwrap()
            .set_modified(SystemTime::now() - STALE_AGE - Duration::from_secs(60))
            .unwrap();

        let (url, bodies) = host("200 OK");
        send_queued(&queue, &url);
        assert_eq!(bodies.try_iter().count(), 0);
        assert!(queued_names(home.path()).is_empty());
    }

    /// Whatever state a file is in, and whoever wrote it.
    #[test]
    fn opting_out_deletes_the_queue() {
        let home = tempfile::tempdir().unwrap();
        let queue = queue_dir(home.path());
        fs::create_dir_all(&queue).unwrap();
        for name in ["live_1_a", "sealed_2_b", "sending_3_sealed_4_c"] {
            fs::write(queue.join(format!("{name}.jsonl")), "{}").unwrap();
        }
        set_enabled_in(home.path(), false).unwrap();
        assert!(queued_names(home.path()).is_empty());
    }
}
