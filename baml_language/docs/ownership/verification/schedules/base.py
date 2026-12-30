"""Shared program text: the classes, functions and starting values every generated program may use."""
import os, sys
sys.path.append(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "model"))      # the parser and the checker live there
from syntax import parse
from checker import Checker, DOC, RULES
from sched import explore, random_run, load, explain, World
PRELUDE = '''
class Base { mut a: int[] mut b: int[] mut n: int }
function eat(own x: int[]) -> void { drop x; }
function risky(own x: int[]) -> int[] { if (x.length() > 1) { throw "risky"; } x }
function slow(own x: int[]) -> int[] { log("slow"); x.push(0); x }
function grab(q: Mutex<int>) -> int lends mut { q } { lend q.lock() }
function part(q: Mutex<Base>) -> int[] lends mut { q } { borrow mut g = q.lock(); lend g.a }
function open(mut s: Base) -> int[] lends mut { mut s } { s.n += 1; defer { s.n = 0; } lend s.a }
function lent(a: int[]) -> int[] lends { a } { defer { log("over"); } lend a }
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
function peek() -> int[] lends { } { lend g.a }
'''
A = ('arr', ('int',))
GT = {'xs': A, 'ys': A, 'n': ('int',), 's': ('Base',)}
VALS = {'xs': [1, 2], 'ys': [4], 'n': 0, 's': {'_': 'Base', 'a': [1], 'b': [], 'n': 0}}

def errs(src, off=DOC): return Checker(src, PP, off, second='defer-any-exit' not in off).check(GT)
def prog(src): return load(src, PP)
