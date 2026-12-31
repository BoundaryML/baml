//! `Telemetry`: the singleton that owns the persistent config file
//! (`<baml_home>/telemetry.toml`), the first-run notice, the opt-out gate,
//! and the handle to the on-disk event queue (see [`super::queue`]).
//! Direct rewrite of Next.js's `packages/next/src/telemetry/storage.ts`
//! in Rust, with delivery upgraded from in-process HTTP to a
//! crash-safe disk queue drained by a detached child process.
//!
//! The persistent state — mirroring Next.js's four `conf` keys:
//!
//! | Next.js key                 | Field in [`Config`]      | Purpose                                  |
//! |-----------------------------|--------------------------|------------------------------------------|
//! | `telemetry.enabled`         | `enabled: bool`          | Persistent opt-in flag                   |
//! | `telemetry.notifiedAt`      | `notified_at: u64`       | Unix ms of first-run notice (0 = never)  |
//! | `telemetry.anonymousId`     | `anonymous_id: String`   | 32-byte hex; sent with every event       |
//! | `telemetry.salt`            | `salt: String`           | 16-byte hex; NEVER SENT (see `one_way_hash`) |
//!
//! Env-var overrides:
//!
//! - `DO_NOT_TRACK=1` → one-shot disable (cross-tool convention)

#![allow(clippy::print_stderr)] // The first-run notice is a deliberate stderr write.

use std::{
    io::{self, IsTerminal, Write as _},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{TELEMETRY_URL, events::TelemetryEvent, post, queue};

/// Config schema version. Bumped on any breaking change to [`Config`].
const SCHEMA_VERSION: u32 = 1;

/// File name of the persistent config file under `<baml_home>`.
const CONFIG_FILE_NAME: &str = "telemetry.toml";

/// Legacy plain-text UUID file. Adopted as `anonymous_id` on first load,
/// then removed. See [`load_or_init_config`].
const LEGACY_ID_FILE_NAME: &str = "telemetry_id";

/// Persistent per-user telemetry state. Written as TOML to
/// `<baml_home>/telemetry.toml`. Every field may be missing: a file holding
/// only `enabled = false` is an opt-out.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Config {
    /// Schema version. Older CLIs writing the same file must not silently
    /// misinterpret newer fields; bumping this is the migration signal.
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,

    /// User's persistent preference. `true` by default; set to `false` by
    /// `baml telemetry disable`.
    #[serde(default = "default_enabled")]
    pub enabled: bool,

    /// Unix ms when we last showed the first-run notice. `0` means the
    /// notice has never been shown; the next invocation will print it.
    #[serde(default)]
    pub notified_at: u64,

    /// Random 32-byte hex string identifying this machine's CLI installs.
    /// Generated on first run; stable across invocations. Sent with every
    /// event. Not tied to identity in any way.
    #[serde(default)]
    pub anonymous_id: String,

    /// Random 16-byte hex string. **Never leaves the machine.** Used only
    /// as a prefix to any value we one-way hash (see [`Telemetry::one_way_hash`]).
    #[serde(default)]
    pub salt: String,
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

const fn default_schema_version() -> u32 {
    SCHEMA_VERSION
}
const fn default_enabled() -> bool {
    true
}

/// The `Telemetry` singleton. Cheap to `load()`; internally reference-counted
/// so cloning is essentially free.
#[derive(Clone)]
pub(crate) struct Telemetry {
    inner: Arc<Inner>,
}

struct Inner {
    config: Mutex<Config>,
    config_path: PathBuf,
    session_id: String,
    /// Whether an env-var overrides the persistent config to `disabled`.
    /// Snapshotted at construction so a race between `record` and env
    /// mutation can't leak an event.
    disabled_by_env: bool,
    /// Path of this process's current live queue file. Recorded events
    /// append here; the rotation timer swaps it out every
    /// [`queue::ROTATE_INTERVAL`] so long-running processes ship events
    /// without waiting for exit.
    live_path: Mutex<PathBuf>,
}

impl Telemetry {
    /// The process-wide singleton. First call loads the config and starts
    /// the rotation timer (relevant only for long-running commands like
    /// `baml lsp`; short commands exit long before the first tick).
    ///
    /// This is what makes `crate::telemetry::record(...)` a one-liner
    /// anywhere in the crate: no loading, no guard-passing.
    pub(crate) fn global() -> &'static Telemetry {
        static GLOBAL: OnceLock<Telemetry> = OnceLock::new();
        GLOBAL.get_or_init(|| {
            let telemetry = Telemetry::load();
            telemetry.spawn_rotation_timer();
            telemetry
        })
    }

    /// Load (and lazily create) the persistent config, migrating from the
    /// legacy `telemetry_id` file if present. Never panics; a config that
    /// cannot be read or created disables telemetry for this process.
    ///
    /// Prefer [`Telemetry::global`] outside of tests and the flush child —
    /// `load()` neither starts the rotation timer nor dedupes instances.
    pub(crate) fn load() -> Self {
        let config_path = config_path();
        let config = load_or_init_config(&config_path, &legacy_id_path());
        let session_id = random_hex_32();
        let disabled_by_env = env_disables();
        let live_path = queue::new_live_path_in(&queue::queue_dir());

        Self {
            inner: Arc::new(Inner {
                config: Mutex::new(config),
                config_path,
                session_id,
                disabled_by_env,
                live_path: Mutex::new(live_path),
            }),
        }
    }

    /// Effective enabled state: persistent `enabled` AND no env-var override
    /// AND a real API key was compiled in.
    pub(crate) fn is_enabled(&self) -> bool {
        if self.inner.disabled_by_env {
            return false;
        }
        if !post::api_key_configured() {
            return false;
        }
        self.inner.config.lock().map(|c| c.enabled).unwrap_or(false)
    }

    /// The path we persist to. Shown by `baml telemetry status` so users
    /// can inspect / delete the file themselves.
    pub(crate) fn config_path(&self) -> &Path {
        &self.inner.config_path
    }

    /// Persistently enable or disable telemetry. Returns the config path on
    /// success so the caller can echo it (matches Next.js's
    /// `telemetry.setEnabled` return value).
    pub(crate) fn set_enabled(&self, enabled: bool) -> Option<PathBuf> {
        let path = &self.inner.config_path;
        // An explicit choice also replaces a file that cannot be parsed.
        let saved = update_config(path, &legacy_id_path(), |current| {
            Ok(Config {
                enabled,
                ..current.unwrap_or_default()
            })
        })
        .ok()?;
        *self.inner.config.lock().ok()? = saved;
        Some(path.clone())
    }

    pub(crate) fn anonymous_id(&self) -> String {
        self.inner
            .config
            .lock()
            .map(|c| c.anonymous_id.clone())
            .unwrap_or_default()
    }

    pub(crate) fn session_id(&self) -> &str {
        &self.inner.session_id
    }

    /// SHA-256(salt || payload). The salt never leaves this machine, so
    /// the digest is stable per-machine but not reversible off it. Used
    /// for anything remotely identifying (e.g. project root path) — see
    /// [`super::project_id`].
    pub(crate) fn one_way_hash(&self, payload: &[u8]) -> String {
        let mut hasher = Sha256::new();
        if let Ok(cfg) = self.inner.config.lock() {
            hasher.update(cfg.salt.as_bytes());
        }
        hasher.update(payload);
        hex::encode(hasher.finalize())
    }

    /// Print the one-time "Attention: BAML collects anonymous telemetry"
    /// notice if we haven't already, then stamp `notified_at`. Suppressed
    /// on non-TTY stderr and in CI so scripts and log-parsers never see it.
    ///
    /// Also suppressed when the user is already opted out — we don't
    /// announce a thing we're not doing.
    pub(crate) fn notify_once(&self) {
        if !self.is_enabled() {
            return;
        }
        if !std::io::stderr().is_terminal() {
            return;
        }
        if env_is_truthy("CI") {
            return;
        }

        let already_notified = self
            .inner
            .config
            .lock()
            .map(|c| c.notified_at != 0)
            .unwrap_or(true);
        if already_notified {
            return;
        }

        print_first_run_notice();
        self.mark_notified();
    }

    /// Stamp `notified_at` in the config as it is on disk now, so an opt-out
    /// saved since this process loaded it is kept, and honored here too.
    fn mark_notified(&self) {
        let saved = update_config(&self.inner.config_path, &legacy_id_path(), |current| {
            Ok(Config {
                notified_at: now_ms(),
                ..current?
            })
        });
        if let (Ok(saved), Ok(mut cfg)) = (saved, self.inner.config.lock()) {
            *cfg = saved;
        }
    }

    /// Record an event. Serializes the complete request body and appends
    /// it to this process's live queue file — one atomic write syscall,
    /// ~10µs. No HTTP happens on the caller's thread, ever; delivery is
    /// the detached flush child's job (see [`queue`]). Because the event
    /// hits disk immediately, it survives panics, Ctrl-C, and SIGKILL.
    pub(crate) fn record(&self, event: TelemetryEvent) {
        if !self.is_enabled() {
            return;
        }
        let Some(body) = post::build_body(self, &event) else {
            return;
        };
        let Ok(line) = serde_json::to_string(&body) else {
            return;
        };
        if let Ok(path) = self.inner.live_path.lock() {
            let _ = queue::append_line(&path, &line);
        }
    }

    /// Seal this process's live file and hand delivery to a detached
    /// child. Non-blocking: total cost is one rename + one process spawn
    /// (~1–2ms), after which the parent is free to exit. Also spawns a
    /// child when older sealed files are waiting, so any backlog from
    /// previous failed sends drains without this invocation having
    /// recorded anything itself.
    pub(crate) fn flush(&self) {
        let sealed = self
            .inner
            .live_path
            .lock()
            .ok()
            .and_then(|path| queue::seal(&path))
            .is_some();
        if sealed || queue::has_sealed_work_in(&queue::queue_dir()) {
            queue::spawn_flush_child();
        }
    }

    /// Rotate + ship on a timer so long-running processes (LSP,
    /// playground) deliver events within [`queue::ROTATE_INTERVAL`]
    /// instead of hoarding them until exit. Short commands exit before
    /// the first tick; the extra sleeping thread costs nothing.
    ///
    /// Each tick first refreshes the config from disk, so a long-running
    /// process notices a `baml telemetry disable` issued in another
    /// terminal within one interval and stops recording (its already-queued
    /// events are then purged by the flush child — see [`queue::drain`]).
    fn spawn_rotation_timer(&self) {
        let this = self.clone();
        let _ = std::thread::Builder::new()
            .name("baml-telemetry-rotate".to_string())
            .spawn(move || {
                loop {
                    std::thread::sleep(queue::ROTATE_INTERVAL);
                    this.refresh_config();
                    this.rotate();
                }
            });
    }

    /// Re-read `telemetry.toml` and adopt its current `enabled` state.
    /// Lets a long-lived process pick up an opt-out (or opt-in) made after
    /// it started, rather than holding the snapshot taken at [`load`].
    /// Best-effort: an unreadable/corrupt file leaves the current state
    /// untouched.
    fn refresh_config(&self) {
        let Ok(contents) = std::fs::read_to_string(&self.inner.config_path) else {
            return;
        };
        let Ok(fresh) = toml::from_str::<Config>(&contents) else {
            return;
        };
        if let Ok(mut cfg) = self.inner.config.lock() {
            *cfg = fresh;
        }
    }

    /// Seal the current live file (if it has events), point new records
    /// at a fresh one, and spawn a child to ship what was sealed.
    fn rotate(&self) {
        let Ok(mut path) = self.inner.live_path.lock() else {
            return;
        };
        if queue::seal(&path).is_some() {
            *path = queue::new_live_path_in(&queue::queue_dir());
            queue::spawn_flush_child();
        }
    }
}

/// RAII guard: on drop, seals the live queue file and spawns the detached
/// flush child (see [`Telemetry::flush`] — non-blocking, ~1–2ms). Keep the
/// guard alive for the duration of the command.
pub(crate) struct InvocationGuard {
    telemetry: Option<Telemetry>,
}

impl InvocationGuard {
    pub(crate) fn new(telemetry: Telemetry) -> Self {
        Self {
            telemetry: Some(telemetry),
        }
    }
}

impl Drop for InvocationGuard {
    fn drop(&mut self) {
        if let Some(t) = self.telemetry.take() {
            t.flush();
        }
    }
}

// ── First-run notice ─────────────────────────────────────────────────────────

/// The one-time "we collect anonymous telemetry" notice.
///
/// Directly modeled on Next.js's four-line notice: magenta bold "Attention:"
/// header, plain factual body, cyan URL. We deliberately keep the notice
/// short — the pitch for *why* to leave telemetry on lives on the docs
/// page, not in a first-run terminal block. Only word we change from
/// Vercel's template is "roadmap and prioritize features" → "a small
/// team like ours decides what to build next," which is more honest for
/// a team our size.
fn print_first_run_notice() {
    let painter = crate::paint::Painter::stderr();
    let attention = painter.accent("Attention:");
    let url = painter.url(TELEMETRY_URL);
    eprintln!("\n{attention} BAML now collects completely anonymous CLI usage telemetry.");
    eprintln!("This is how a small team like ours decides what to build next.");
    eprintln!("Learn more, including how to opt out, at:");
    eprintln!("{url}\n");
}

// ── Config file I/O ──────────────────────────────────────────────────────────

fn config_path() -> PathBuf {
    baml_release::baml_home().join(CONFIG_FILE_NAME)
}

fn legacy_id_path() -> PathBuf {
    baml_release::baml_home().join(LEGACY_ID_FILE_NAME)
}

/// Load `telemetry.toml`, creating it (or the identity it lacks) if needed.
/// A file that is there but cannot be read may hold an opt-out, so it is left
/// alone and telemetry is off.
///
/// Both file paths are parameters so tests can point them into a tempdir
/// without touching `BAML_HOME`. Production callers pass
/// `config_path()` / `legacy_id_path()`.
fn load_or_init_config(path: &Path, legacy_path: &Path) -> Config {
    let loaded = match read_config(path) {
        Ok(Some(config))
            if !config.enabled
                || !(config.anonymous_id.is_empty() || config.salt.is_empty()) =>
        {
            Ok(config)
        }
        Ok(_) => update_config(path, legacy_path, |current| current),
        Err(error) => Err(error),
    };
    loaded.unwrap_or_else(|_| Config {
        enabled: false,
        ..Config::default()
    })
}

/// The saved config, or `None` when there is no file. An empty file is an
/// error: older CLIs truncate the file before they write it.
fn read_config(path: &Path) -> io::Result<Option<Config>> {
    let contents = match std::fs::read_to_string(path) {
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
    path: &Path,
    legacy_path: &Path,
    change: impl FnOnce(io::Result<Config>) -> io::Result<Config>,
) -> io::Result<Config> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    let lock = std::fs::File::create(path.with_extension("lock"))?;
    lock.lock()?;

    let mut config = change(read_config(path).map(Option::unwrap_or_default))?;
    let mut adopted_legacy = false;
    if config.anonymous_id.is_empty() {
        let legacy = std::fs::read_to_string(legacy_path).unwrap_or_default();
        adopted_legacy = !legacy.trim().is_empty();
        config.anonymous_id = if adopted_legacy {
            legacy.trim().to_owned()
        } else {
            random_hex_32()
        };
    }
    if config.salt.is_empty() {
        config.salt = random_hex_16();
    }

    let serialized = toml::to_string_pretty(&config).map_err(io::Error::other)?;
    // Write through a symlink, such as one into a dotfiles repository.
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut file = tempfile::NamedTempFile::new_in(target.parent().unwrap_or(dir))?;
    file.write_all(serialized.as_bytes())?;
    file.persist(&target)?;
    if adopted_legacy {
        let _ = std::fs::remove_file(legacy_path);
    }
    Ok(config)
}

// ── Env-var / helpers ────────────────────────────────────────────────────────

/// Whether `DO_NOT_TRACK` opts telemetry out for this invocation. Snapshotted
/// once at [`Telemetry::load`] so opt-out is deterministic across the run. An
/// unparseable value opts out: we never track on a value we cannot read.
fn env_disables() -> bool {
    baml_env::bool_var("DO_NOT_TRACK")
        .unwrap_or(Some(true))
        .unwrap_or(false)
}

pub(crate) fn env_is_truthy(name: &str) -> bool {
    match baml_env::raw_var(name) {
        Some(value) => {
            let v = value.trim().to_ascii_lowercase();
            !v.is_empty() && !matches!(v.as_str(), "0" | "false" | "no" | "off")
        }
        None => false,
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn random_hex_32() -> String {
    // Two v4 UUIDs concatenated = 32 hex bytes. Avoids adding a `rand`
    // dep just for this; `uuid` is already in the workspace.
    let a = uuid::Uuid::new_v4().simple().to_string();
    let b = uuid::Uuid::new_v4().simple().to_string();
    format!("{a}{b}")
}

fn random_hex_16() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, MutexGuard, OnceLock};

    use super::*;

    /// Serializes access to env vars across tests in this file. Rust's
    /// default test runner uses a thread pool, so any test that mutates
    /// `BAML_HOME` (or any other process-wide env var) races the others.
    /// Every test in this module that touches env vars acquires this
    /// mutex first, so they run one at a time.
    fn env_lock() -> MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        // A poisoned mutex just means a previous test panicked while
        // holding it — recover and keep going; the panic was already
        // reported by that test's own failure.
        LOCK.get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A fresh install should mint an `anonymous_id` (32 bytes = 64 hex
    /// chars) and `salt` (16 bytes = 32 hex chars), default to
    /// `enabled = true`, and leave `notified_at = 0` so the next
    /// invocation prints the notice.
    ///
    /// Passes an explicit (nonexistent) `legacy_path` so a real
    /// `~/.baml/telemetry_id` on the developer's machine can't leak into
    /// the assertion.
    #[test]
    fn fresh_config_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("telemetry.toml");
        let legacy = dir.path().join("no_such_legacy_file");
        let cfg = load_or_init_config(&path, &legacy);

        assert_eq!(cfg.schema_version, SCHEMA_VERSION);
        assert!(cfg.enabled);
        assert_eq!(cfg.notified_at, 0);
        assert_eq!(cfg.anonymous_id.len(), 64, "32-byte hex id");
        assert_eq!(cfg.salt.len(), 32, "16-byte hex salt");
        assert!(path.exists(), "config should be persisted on first load");
    }

    /// A subsequent load returns the same `anonymous_id` and `salt` — the
    /// whole point of persisting is dedupe across invocations.
    #[test]
    fn config_persists_across_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("telemetry.toml");
        let legacy = dir.path().join("no_such_legacy_file");
        let first = load_or_init_config(&path, &legacy);
        let second = load_or_init_config(&path, &legacy);
        assert_eq!(first.anonymous_id, second.anonymous_id);
        assert_eq!(first.salt, second.salt);
    }

    /// A legacy plain-UUID `telemetry_id` file must be adopted as
    /// `anonymous_id`, the new TOML must be written, and the legacy file
    /// removed. `notified_at` must stay 0 so existing installs see the
    /// notice — that's the whole point of the migration for #4018.
    #[test]
    fn legacy_id_migrates_and_shows_notice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE_NAME);
        let legacy = dir.path().join(LEGACY_ID_FILE_NAME);

        let legacy_id = "abc123def456abc123def456abc123de";
        std::fs::write(&legacy, legacy_id).unwrap();

        let cfg = load_or_init_config(&path, &legacy);

        assert_eq!(cfg.anonymous_id, legacy_id);
        assert_eq!(
            cfg.notified_at, 0,
            "existing users must still see the notice"
        );
        assert!(!legacy.exists(), "legacy file should be removed");
        assert!(path.exists(), "new telemetry.toml should exist");
    }

    /// A file holding only the opt-out is an opt-out, and is left as written.
    #[test]
    fn an_opt_out_without_an_identity_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE_NAME);
        let legacy = dir.path().join(LEGACY_ID_FILE_NAME);
        std::fs::write(&path, "enabled = false\n").unwrap();

        assert!(!load_or_init_config(&path, &legacy).enabled);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "enabled = false\n"
        );
    }

    /// Only what the file lacks is minted.
    #[test]
    fn a_missing_salt_does_not_replace_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE_NAME);
        let legacy = dir.path().join(LEGACY_ID_FILE_NAME);
        std::fs::write(&path, "anonymous_id = \"abc\"\nnotified_at = 7\n").unwrap();

        let config = load_or_init_config(&path, &legacy);
        assert_eq!(config.anonymous_id, "abc");
        assert_eq!(config.notified_at, 7);
        assert_eq!(config.salt.len(), 32);
        assert_eq!(load_or_init_config(&path, &legacy).salt, config.salt);
    }

    /// A file that cannot be parsed may hold an opt-out: telemetry is off and
    /// the file stays. An empty one is another CLI's write in progress.
    #[test]
    fn an_unreadable_config_disables_telemetry_and_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE_NAME);
        let legacy = dir.path().join(LEGACY_ID_FILE_NAME);
        for contents in ["", "enabled = false\nsalt = ", "enabled = \"no\"\n"] {
            std::fs::write(&path, contents).unwrap();
            assert!(
                !load_or_init_config(&path, &legacy).enabled,
                "{contents:?}"
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), contents);
        }
    }

    /// Commands that start together agree on one identity, and none of them
    /// undoes an opt-out.
    #[test]
    fn concurrent_commands_keep_the_identity_and_the_opt_out() {
        for _ in 0..20 {
            let dir = tempfile::tempdir().unwrap();
            let path = &dir.path().join(CONFIG_FILE_NAME);
            let legacy = &dir.path().join(LEGACY_ID_FILE_NAME);
            let ids: Vec<String> = std::thread::scope(|scope| {
                let commands: Vec<_> = (0..6)
                    .map(|_| {
                        scope.spawn(move || {
                            let id = load_or_init_config(path, legacy).anonymous_id;
                            update_config(path, legacy, |current| {
                                Ok(Config {
                                    enabled: false,
                                    ..current?
                                })
                            })
                            .unwrap();
                            id
                        })
                    })
                    .collect();
                commands.into_iter().map(|c| c.join().unwrap()).collect()
            });
            let saved = load_or_init_config(path, legacy);
            assert!(!saved.enabled);
            assert_eq!(ids, vec![saved.anonymous_id; 6]);
        }
    }

    /// An opt-out saved while the first-run notice is on screen survives it.
    #[test]
    fn the_notice_does_not_undo_an_opt_out() {
        let _lock = env_lock();
        let dir = tempfile::tempdir().unwrap();
        let _guard = EnvGuard::set("BAML_HOME", dir.path().to_str().unwrap());

        let showing_notice = Telemetry::load();
        Telemetry::load().set_enabled(false).unwrap();
        showing_notice.mark_notified();

        assert!(!showing_notice.is_enabled());
        let saved = read_config(&config_path()).unwrap().unwrap();
        assert!(!saved.enabled);
        assert_ne!(saved.notified_at, 0);
    }

    /// `set_enabled(false)` persists to disk. A subsequent `Telemetry::load`
    /// must see the disabled state.
    #[test]
    fn set_enabled_persists() {
        let _lock = env_lock();
        let dir = tempfile::tempdir().unwrap();
        let _guard = EnvGuard::set("BAML_HOME", dir.path().to_str().unwrap());

        let t = Telemetry::load();
        let path = t.set_enabled(false).expect("write should succeed");
        assert_eq!(path, config_path());

        let t2 = Telemetry::load();
        let cfg = t2.inner.config.lock().unwrap();
        assert!(!cfg.enabled);
    }

    /// `one_way_hash(salt, payload)` is deterministic per-Telemetry and
    /// changes if the payload changes. The output is 64 hex chars (SHA-256).
    #[test]
    fn one_way_hash_stable_per_salt() {
        let _lock = env_lock();
        let dir = tempfile::tempdir().unwrap();
        let _guard = EnvGuard::set("BAML_HOME", dir.path().to_str().unwrap());

        let t = Telemetry::load();
        let h1 = t.one_way_hash(b"my-project");
        let h2 = t.one_way_hash(b"my-project");
        assert_eq!(h1, h2, "same salt + same payload → same hash");
        assert_eq!(h1.len(), 64);
        assert!(h1.chars().all(|c| c.is_ascii_hexdigit()));

        let h3 = t.one_way_hash(b"other-project");
        assert_ne!(h1, h3);
    }

    /// `DO_NOT_TRACK=1` (the cross-tool convention) shuts things off
    /// regardless of what the config file says.
    #[test]
    fn do_not_track_disables() {
        let _lock = env_lock();
        let dir = tempfile::tempdir().unwrap();
        let _home = EnvGuard::set("BAML_HOME", dir.path().to_str().unwrap());
        let _dnt = EnvGuard::set("DO_NOT_TRACK", "1");

        let t = Telemetry::load();
        assert!(!t.is_enabled());
    }

    /// `record()` writes the full request body to the live queue file
    /// immediately — this is the crash-safety property: an event is on
    /// disk the moment it's recorded, not at process exit.
    #[test]
    fn record_appends_to_live_file_immediately() {
        let _lock = env_lock();
        let dir = tempfile::tempdir().unwrap();
        let _home = EnvGuard::set("BAML_HOME", dir.path().to_str().unwrap());
        // This repo's `.envrc` exports `DO_NOT_TRACK=1`.
        let _track = EnvGuard::unset("DO_NOT_TRACK");

        let t = Telemetry::load();
        t.record(TelemetryEvent::cli_invocation("fmt"));

        let live = t.inner.live_path.lock().unwrap().clone();
        let contents = std::fs::read_to_string(&live).expect("live file exists after record");
        let line = contents.lines().next().expect("one event line");
        let body: serde_json::Value = serde_json::from_str(line).expect("line is a full body");
        assert_eq!(body["event"], "cli_invocation");
        assert_eq!(body["properties"]["command"], "fmt");
    }

    /// `flush()` seals the live file (rename to `sealed_*`) so a flush
    /// child can claim it. The parent-side cost is just that rename —
    /// no joins, no network.
    #[test]
    fn flush_seals_live_file() {
        let _lock = env_lock();
        let dir = tempfile::tempdir().unwrap();
        let _home = EnvGuard::set("BAML_HOME", dir.path().to_str().unwrap());
        // This repo's `.envrc` exports `DO_NOT_TRACK=1`.
        let _track = EnvGuard::unset("DO_NOT_TRACK");

        let t = Telemetry::load();
        t.record(TelemetryEvent::cli_invocation("check"));
        let live = t.inner.live_path.lock().unwrap().clone();
        assert!(live.exists());

        // Note: flush() also spawns the detached child, which will try to
        // claim + send the sealed file. In tests the child is the test
        // binary, which has no `__flush-telemetry` command, so it exits
        // immediately without touching the queue.
        t.flush();
        assert!(!live.exists(), "live file renamed away");

        let queue_dir = queue::queue_dir();
        let sealed_exists = std::fs::read_dir(&queue_dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("sealed_"));
        assert!(sealed_exists, "sealed file waiting for the flush child");
    }

    /// When opted out via env, `record()` writes nothing at all — the
    /// event never touches disk.
    #[test]
    fn record_writes_nothing_when_disabled() {
        let _lock = env_lock();
        let dir = tempfile::tempdir().unwrap();
        let _home = EnvGuard::set("BAML_HOME", dir.path().to_str().unwrap());
        let _disable = EnvGuard::set("DO_NOT_TRACK", "1");

        let t = Telemetry::load();
        t.record(TelemetryEvent::cli_invocation("fmt"));

        let live = t.inner.live_path.lock().unwrap().clone();
        assert!(!live.exists(), "no queue file when opted out");
    }

    /// Scoped set/restore of a process env var. Callers must hold
    /// `env_lock()` first — the guard mutates process-global state and
    /// is unsafe to overlap with any other reader on another thread.
    struct EnvGuard {
        name: &'static str,
        prior: Option<String>,
    }

    impl EnvGuard {
        #[allow(unsafe_code)] // `env::set_var` is `unsafe` on 2024 edition; scoped to test guard.
        fn set(name: &'static str, value: &str) -> Self {
            let prior = baml_env::raw_var(name);
            // SAFETY: callers hold `env_lock()`; no other test thread is
            // reading env vars during this guard's lifetime.
            unsafe {
                std::env::set_var(name, value);
            }
            Self { name, prior }
        }
    }

    impl EnvGuard {
        #[allow(unsafe_code)] // See `set`.
        fn unset(name: &'static str) -> Self {
            let prior = baml_env::raw_var(name);
            // SAFETY: callers hold `env_lock()`; see `EnvGuard::set`.
            unsafe {
                std::env::remove_var(name);
            }
            Self { name, prior }
        }
    }

    impl Drop for EnvGuard {
        #[allow(unsafe_code)] // Symmetric with `set` above.
        fn drop(&mut self) {
            // SAFETY: see `EnvGuard::set`.
            unsafe {
                match self.prior.take() {
                    Some(v) => std::env::set_var(self.name, v),
                    None => std::env::remove_var(self.name),
                }
            }
        }
    }
}
