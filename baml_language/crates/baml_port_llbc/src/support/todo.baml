/// Marks Rust the port does not translate yet; `what` names it.
function todo_port<T>(what: string) -> T {
  baml.sys.panic("not ported: " + what)
}
