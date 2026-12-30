"""Shared program text: the classes, functions and starting values every generated program may use."""
from syntax import parse
from checker import Checker, DOC, RULES
from sched import explore, random_run, load, explain, World
PRELUDE = '''
class Base { mut a: int[] mut b: int[] mut n: int }
function eat(own x: int[]) -> void { drop x; }
function risky(own x: int[]) -> int[] { if (x.length() > 1) { throw "risky"; } x }
function slow(own x: int[]) -> int[] { log("slow"); x.push(0); x }
function grab(q: Mutex<int>) -> mut int loans { q } { loan q.lock() }
function part(q: Mutex<Base>) -> mut int[] loans { q } { borrow mut g = q.lock(); loan g.a }
function open(mut s: Base) -> mut int[] loans { mut s } { s.n += 1; defer { s.n = 0; } loan s.a }
function lent(a: int[]) -> int[] loans { a } { defer { log("over"); } loan a }
function pushes(mut a: int[], v: int) -> void { a.push(v); log("pushed"); a.push(v); }
function fan(mut s: Base) -> int { scope { spawn |mut s.a| { s.a.push(1); }; spawn |mut s.b| { s.b.push(2); }; } s.a.length() }
'''
PP = parse(PRELUDE)
START = '''own m = Mutex.new(0);
own k = Mutex.new(Base { a: [1], b: [], n: 0 });
own r: Channel<int[]> = Channel.new();
own tx = r.sender();
'''
GLOBALS = '''immortal g = Base { a: [5], b: [6], n: 7 };
immortal gm = Mutex.new(0);
function peek() -> int[] loans { } { loan g.a }
'''
A = ('arr', ('int',))
GT = {'xs': A, 'ys': A, 'n': ('int',), 's': ('Base',)}
VALS = {'xs': [1, 2], 'ys': [4], 'n': 0, 's': {'_': 'Base', 'a': [1], 'b': [], 'n': 0}}

def errs(src, off=DOC): return Checker(src, PP, off).check(GT)
def prog(src): return load(src, PP)
