function f() -> int {
    scope   { spawn { foo() } }
    own x = scope{ own job = spawn { 1 }; await job };
    own y = scope { x };
    own scope = 3;
    y + scope
}
