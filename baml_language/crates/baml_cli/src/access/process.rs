//! Finds the agent process that runs this command, for agents whose subagents
//! get IDs of their own but run in the agent's process.

/// How far up to look. Agents run commands through a shell or two.
const MOST_ANCESTORS: usize = 32;

/// One process, told apart from a later one that reuses its ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ProcessStamp {
    pub id: u32,
    pub started: u64,
}

impl ProcessStamp {
    pub(crate) fn bytes_to_hash(self) -> [u8; 12] {
        let mut bytes = [0; 12];
        bytes[..4].copy_from_slice(&self.id.to_le_bytes());
        bytes[4..].copy_from_slice(&self.started.to_le_bytes());
        bytes
    }
}

/// What is known about one process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProcessInfo {
    pub stamp: ProcessStamp,
    pub parent: u32,
    pub name: String,
}

/// The nearest process above this one called `name`. None for a process that
/// was detached from it, and on systems this can't look at.
pub(crate) fn nearest_ancestor(name: &str) -> Option<ProcessStamp> {
    nearest_ancestor_in(std::process::id(), name, process_info)
}

fn nearest_ancestor_in(
    start: u32,
    name: &str,
    mut info: impl FnMut(u32) -> Option<ProcessInfo>,
) -> Option<ProcessStamp> {
    let mut current = info(start)?.parent;
    for _ in 0..MOST_ANCESTORS {
        if current <= 1 {
            return None;
        }
        let process = info(current)?;
        if process.name == name {
            return Some(process.stamp);
        }
        current = process.parent;
    }
    None
}

#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "macOS tells about other processes only through libc"
)]
fn process_info(id: u32) -> Option<ProcessInfo> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `info` is a buffer of `size` bytes, which the call fills in.
    let written = unsafe {
        libc::proc_pidinfo(
            id as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    // SAFETY: the call filled in all of it.
    let info = unsafe { info.assume_init() };
    let name = info
        .pbi_comm
        .iter()
        .take_while(|&&byte| byte != 0)
        .map(|&byte| byte as u8 as char)
        .collect();
    Some(ProcessInfo {
        stamp: ProcessStamp {
            id,
            started: info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec,
        },
        parent: info.pbi_ppid,
        name,
    })
}

#[cfg(target_os = "linux")]
fn process_info(id: u32) -> Option<ProcessInfo> {
    let stat = std::fs::read_to_string(format!("/proc/{id}/stat")).ok()?;
    parse_linux_stat(id, &stat)
}

/// `/proc/<id>/stat`: `id (name) state parent …`, where the start time is the
/// 22nd field. The name can hold spaces and parentheses.
#[cfg(any(target_os = "linux", test))]
fn parse_linux_stat(id: u32, stat: &str) -> Option<ProcessInfo> {
    let (before, after) = stat.rsplit_once(')')?;
    let name = before.split_once('(')?.1.to_owned();
    let fields: Vec<&str> = after.split_whitespace().collect();
    Some(ProcessInfo {
        stamp: ProcessStamp {
            id,
            started: fields.get(19)?.parse().ok()?,
        },
        parent: fields.get(1)?.parse().ok()?,
        name,
    })
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn process_info(_id: u32) -> Option<ProcessInfo> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(id: u32, parent: u32, name: &str) -> ProcessInfo {
        ProcessInfo {
            stamp: ProcessStamp {
                id,
                started: u64::from(id) * 10,
            },
            parent,
            name: name.to_owned(),
        }
    }

    fn tree(processes: &[ProcessInfo]) -> impl FnMut(u32) -> Option<ProcessInfo> + '_ {
        |id| {
            processes
                .iter()
                .find(|process| process.stamp.id == id)
                .cloned()
        }
    }

    #[test]
    fn the_nearest_agent_process_is_found() {
        // What opencode looked like: two `opencode` processes, then a terminal
        // and a shell for each command. Subagents run in the same process.
        let processes = [
            process(84, 1, "opencode"),
            process(85, 84, "opencode"),
            process(86, 85, "opencode-pty"),
            process(87, 86, "bash"),
            process(88, 87, "baml"),
            process(90, 86, "bash"),
            process(91, 90, "baml"),
        ];
        let parent = nearest_ancestor_in(88, "opencode", tree(&processes));
        assert_eq!(parent.map(|stamp| stamp.id), Some(85));
        assert_eq!(
            parent,
            nearest_ancestor_in(91, "opencode", tree(&processes))
        );
    }

    #[test]
    fn a_detached_process_has_no_agent_above_it() {
        let processes = [process(87, 1, "bash"), process(88, 87, "baml")];
        assert_eq!(nearest_ancestor_in(88, "opencode", tree(&processes)), None);
        assert_eq!(nearest_ancestor_in(5, "opencode", tree(&processes)), None);
    }

    #[test]
    fn linux_names_with_spaces_and_parentheses_are_read() {
        let stat = "42 (my (odd) name) S 7 42 42 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 \
                    123456 1000 10";
        let info = parse_linux_stat(42, stat).unwrap();
        assert_eq!(info.name, "my (odd) name");
        assert_eq!(info.parent, 7);
        assert_eq!(info.stamp.started, 123456);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn this_process_can_be_looked_at() {
        let info = process_info(std::process::id()).unwrap();
        assert_ne!(info.parent, 0);
        assert!(!info.name.is_empty());
        assert_eq!(process_info(std::process::id()), Some(info));
    }
}
