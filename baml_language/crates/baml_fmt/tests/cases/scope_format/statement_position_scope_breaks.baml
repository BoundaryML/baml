function f() -> int {
    scope   { spawn { foo() } }
    let x = scope{ let job = spawn { 1 }; await job };
    let y = scope { x };
    let scope = 3;
    y + scope
}
