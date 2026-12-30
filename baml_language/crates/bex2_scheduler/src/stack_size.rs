//! Sizes of task stacks, the same for both execution models.

/// Largest stack of the program's main task (8 MiB).
pub const MAIN_STACK_USABLE: usize = 8 * 1024 * 1024;

/// Largest stack of a spawned task: 1 MiB.
///
/// It is reserved, not used: 64-bit Unix maps it lazily, and in the stackless
/// model stacks start smaller and grow. Native targets without lazily mapped
/// stacks (Windows, 32-bit) use 256 KiB, because they pay for all of it.
pub const DEFAULT_TASK_STACK_USABLE: usize =
    if cfg!(any(stackless, all(unix, target_pointer_width = "64"))) {
        1024 * 1024
    } else {
        256 * 1024
    };
