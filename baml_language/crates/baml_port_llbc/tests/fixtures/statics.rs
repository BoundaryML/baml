//! A static that changes is one value, not a copy at each use.

use std::sync::atomic::{AtomicBool, Ordering};

static QUIET: AtomicBool = AtomicBool::new(false);
static NAMES: [&str; 2] = ["a", "b"];

fn set_quiet(yes: bool) {
    QUIET.store(yes, Ordering::Relaxed);
}

fn quiet() -> bool {
    QUIET.load(Ordering::Relaxed)
}

#[test]
fn ported_code_shares_a_static() {
    assert!(!quiet());
    set_quiet(true);
    assert!(quiet());
    set_quiet(false);
    assert!(!quiet());
    assert_eq!(NAMES[1], "b");
}
