function fail<T>(x: T) -> int throws T {
    throw x
}
function main_test() -> string throws never {
    let r = fail<string>("boom") catch (e) { _ => -1 };
    "caught " + r.to_string()
}
