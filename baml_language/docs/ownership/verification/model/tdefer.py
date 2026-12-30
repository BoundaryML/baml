"""`loan` ends the function; its values and `defer`s wait until the loan is over. (program, accepted?, order printed)"""
import sys
from fuzz import *
import interp
OPEN = 'function open(mut f: Foo) -> mut Car[] loans { mut f } { f.items.push(Car { name: "door" }); defer { log("shut"); f.items.remove(0); } loan f.items }\n'
T = {
'own value': ('function f() -> int[] loans { } { own t = [1]; loan t }\nborrow x = f();\nprint(x);', 1),
'own value, mut': ('function f() -> mut int[] loans { } { own t = [1]; defer { log("bye"); print(t); } loan t }\nborrow mut x = f();\nx.push(2);\nlog("use");', 1, 'use bye'),
'own param': ('function f(own c: Car) -> Car loans { } { loan c }\nborrow x = f(Car { name: "a" });\nprint(x);', 1),
'one or the other': ('function f(a: int[]) -> int[] loans { a } { if (a.length() > 9) { loan a } else { own t = [1]; loan t } }\nborrow x = f(xs);\nprint(x);', 1),
'cannot keep it': ('function f() -> int[] loans { } { own t = [1]; loan t }\nown x = f();', 0),
'order': ('function f() -> int[] loans { } { defer { log("a"); } own t = [1]; defer { log("b"); } loan t }\nborrow x = f();\nlog("use");\ndrop x;\nlog("after");', 1, 'use b a after'),
'block end': ('function f() -> int[] loans { } { own t = [1]; defer { log("bye"); } loan t }\n{ borrow x = f(); log("use"); }\nlog("after");', 1, 'use bye after'),
'unnamed': ('function f() -> int[] loans { } { own t = [1]; defer { log("bye"); } loan t }\nprint(f());\nlog("after");', 1, 'bye after'),
'unnamed, passed on': ('function f() -> int[] loans { } { own t = [1]; defer { log("bye"); } loan t }\nborrow y = smallest(f(), ys);\nlog("use");\nprint(y);', 1, 'use bye'),
'passed through': ('function f() -> int[] loans { } { own t = [1]; defer { log("in"); } loan t }\nfunction g() -> int[] loans { } { defer { log("out"); } borrow x = f(); loan x }\nborrow y = g();\nlog("use");\nprint(y);', 1, 'use in out'),
'open': (OPEN + 'borrow mut c = open(mut foo);\nlog("use");\nc.remove(0);\ndrop c;\nprint(foo);', 1, 'use shut'),
'open, peek': (OPEN + 'borrow mut c = open(mut foo);\nprint(foo.name);\nprint(c);', 0),
'defer not in clause': ('function f(mut f: Foo) -> Car[] loans { f.items } { defer { f.items = []; } loan f.items }\nborrow x = f(mut foo);\nborrow y = foo.items;\ndrop x;\nprint(y);', 0),
'defer reads, not in clause': ('function f(a: int[], b: int[]) -> int[] loans { a } { defer { print(b); } loan a }\nborrow x = f(xs, ys);\ndrop ys;\nprint(x);', 0),
'defer through a name': ('function f(a: int[], b: int[]) -> int[] loans { a } { borrow q = b; defer { print(q); } loan a }\nborrow x = f(xs, ys);\ndrop ys;\nprint(x);', 0),
'other loan still held': (OPEN + 'function g(mut f: Foo, a: int[]) -> int[] loans { a } { borrow mut c = open(mut f); loan a }\nborrow x = g(mut foo, xs);\nprint(foo);\nprint(x);', 0),
'other loan dropped': (OPEN + 'function g(mut f: Foo, a: int[]) -> int[] loans { a } { borrow mut c = open(mut f); drop c; loan a }\nborrow x = g(mut foo, xs);\nprint(foo);\nprint(x);', 1),
'defer after give': ('defer { print(xs); }\narchive(own xs);', 0),
'defer under a borrow': ('borrow x = xs;\ndefer { xs.push(1); }', 0),
'borrow after a defer': ('defer { xs.push(1); }\nborrow x = xs;\nprint(x);', 1),
'block value then defer': ('borrow x = { defer { foo.items = []; } borrow y = foo.items; y };\nprint(x);', 0),
'defer gives own value away': ('function f() -> int[] loans { } { own t = [1]; defer { archive(own t); } loan t }\nborrow x = f();\nprint(x);', 1),
'defer, two gives': ('function f() -> int[] loans { } { own t = [1]; defer { print(t); } defer { archive(own t); } loan t }\nborrow x = f();', 0),
'loan in a defer': ('function f(a: int[]) -> int[] loans { a } { defer { loan a } loan a }', 0),
'spawn in a defer': ('scope { defer { spawn { print(xs); }; } }', 0),
'lock': ('function f(m: Handle<Foo>) -> mut Foo loans { m } { loan m.lock() }\nown q = Mutex.new(Foo { items: [], name: "a" });\nborrow mut g = f(q);\nborrow mut c = g.items;\nc.push(Car { name: "k" });', 1),
'lock piece': ('function f(m: Handle<Foo>) -> mut Car[] loans { m } { borrow mut g = m.lock(); loan g.items }\nown q = Mutex.new(Foo { items: [], name: "a" });\nborrow mut c = f(q);\nc.push(Car { name: "k" });\ndrop c;\nborrow mut d = f(q);\nd.push(Car { name: "k" });', 1),
'view over own part': ('function f(a: int[]) -> Zip<int, int> loans { a } { own t = [1]; borrow z = Zip { first: a, second: t, curr: 0 }; loan z }\nborrow z = f(xs);\nprint(z);', 1),
'view over a lock': ('function f(m: Handle<int[]>) -> mut Cursor loans { m } { borrow mut g = m.lock(); borrow mut c = Cursor { items: mut g, at: 0 }; loan c }\nown q = Mutex.new([1]);\nborrow mut c = f(q);\nc.step();\ndrop c;\nborrow d = q.lock();\nprint(d);', 1),
'loaned in a loop': ('function f() -> int[] loans { } { own t = [1]; defer { log("bye"); } loan t }\nfor (borrow i in f()) { log("use"); }\nlog("after");', 1, 'use bye after'),
'loop variable': ('function f(a: Car[], b: Car[]) -> Car loans { b } { for (borrow x in a) { loan x } loan b[0] }\nborrow y = f(cars, foo.items);\ncars.push(Car { name: "z" });\nprint(y);', 0),
'early loan in a loop': ('function f(a: Car[]) -> Car loans { a } { defer { log("bye"); } for (borrow x in a) { defer { log("step"); } loan x } loan a[0] }\nborrow y = f(cars);\nlog("use");\nprint(y);', 1, 'use step bye'),
'defer moved early': ('own t = [1];\n{ defer { print(t); } }\narchive(own t);', 1),
}
if __name__ == '__main__':
    fail = 0
    for k, (s, want, *order) in T.items():
        e = Checker(s, PP).check(GT); out = []
        it = Interp(PP, s, False); ev = it.ev
        def spy(x, ev=ev):
            if x.k == 'call' and x.f == 'log': out.append(x.args[0][1].v); return None
            return ev(x)
        it.ev = spy; b = None
        try: it.run(VALS()); it.finish()
        except Bad as x: b = x
        except interp.Stop: pass
        good = bool(e) != bool(want) and not (want and b) and (not order or ' '.join(out) == order[0])
        fail += not good
        print('ok  ' if good else 'FAIL', k.ljust(28), e[:1] or '', b or '', ' '.join(out) if not good else '')
    sys.exit(bool(fail))
