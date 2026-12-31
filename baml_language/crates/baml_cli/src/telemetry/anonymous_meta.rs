use std::sync::OnceLock;

use serde::Serialize;

use super::storage::env_is_truthy;

#[derive(Debug, Clone, Serialize)]
pub(crate) struct AnonymousMeta {
    pub system_platform: &'static str,
    pub system_architecture: &'static str,
    pub cpu_count: usize,
    pub is_docker: bool,
    pub is_wsl: bool,
    pub is_ci: bool,
    pub ci_name: Option<String>,
    pub cli_version: &'static str,
    pub channel: &'static str,
}

pub(crate) fn get() -> &'static AnonymousMeta {
    static META: OnceLock<AnonymousMeta> = OnceLock::new();
    META.get_or_init(compute)
}

fn compute() -> AnonymousMeta {
    let cpu_count = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(0);

    let ci_name = baml_env::raw_var("CI").filter(|v| !v.is_empty());

    AnonymousMeta {
        system_platform: std::env::consts::OS,
        system_architecture: std::env::consts::ARCH,
        cpu_count,
        is_docker: detect_docker(),
        is_wsl: detect_wsl(),
        is_ci: env_is_truthy("CI"),
        ci_name,
        cli_version: baml_version::CANONICAL_VERSION,
        channel: baml_version::CHANNEL,
    }
}

/// Best-effort Docker detection. On Linux, the two conventional signals are
/// `/.dockerenv` (canonical marker file) and cgroup entries mentioning
/// "docker". On other OSes we return `false`; container platforms there
/// (e.g. macOS's `com.docker.docker`) run Linux inside a VM anyway, so
/// this check would fire from inside the container regardless.
fn detect_docker() -> bool {
    if std::path::Path::new("/.dockerenv").exists() {
        return true;
    }
    if let Ok(cgroup) = std::fs::read_to_string("/proc/1/cgroup") {
        if cgroup.contains("docker") || cgroup.contains("containerd") {
            return true;
        }
    }
    false
}

fn detect_wsl() -> bool {
    if let Ok(version) = std::fs::read_to_string("/proc/version") {
        let v = version.to_ascii_lowercase();
        return v.contains("microsoft") || v.contains("wsl");
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_reports_this_platform() {
        let m = get();
        assert_eq!(m.system_platform, std::env::consts::OS);
        assert_eq!(m.system_architecture, std::env::consts::ARCH);
        assert_eq!(m.cli_version, baml_version::CANONICAL_VERSION);
        assert_eq!(m.channel, baml_version::CHANNEL);
    }

    #[test]
    fn meta_is_memoized() {
        let a = get() as *const _;
        let b = get() as *const _;
        assert_eq!(a, b);
    }
}
