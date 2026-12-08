function f(cb: (x: int, y?: int) -> int throws never) -> int throws never { cb(1) }
function g(cb: (x: int, y?: int) -> int throws never) -> int throws never { cb(1, y = 2) }
function inc(x: int, y: int = 0) -> int throws never { x + 1 + y }
function main_test() -> int throws never { f(inc) * 100 + g(inc) }
