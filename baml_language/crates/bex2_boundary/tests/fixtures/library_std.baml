// A program that needs a standard-library archive (`string.trim` is a
// `rust "std_core"` function): pack must find `libstd_core.a`.

function tidy(s: string) -> string throws never { s.trim() }
