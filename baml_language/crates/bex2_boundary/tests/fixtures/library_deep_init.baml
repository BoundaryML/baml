// A global initializer that recurses deeply: `baml_lib_init` must fail with
// StackOverflow, even from a host thread with a small stack.

function recurse(n: int) -> int throws never { if (n == 0) { 0 } else { recurse(n - 1) + 1 } }

global D = recurse(1000000);

function get_d() -> int throws never { D }
