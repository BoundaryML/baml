"""Programs with a known answer: accepted or not, and what the full set of schedules must show.
2 = accepted, but goes wrong because the runtime is broken on purpose (see MUT in sched.py).
Each accepted (and each rejected, run anyway) program is explored in FULL and FAST mode, which must agree."""
import sys
from base import *
# name: (program, accepted by the doc's rules, {expected facts}, options)
#   out: number of outcomes   dead: is a deadlock possible   bad: kinds that must show (any one of them), '' = none
#   logs: what the main task wrote, in order   ends: the error the program ends with. Not given: an accepted program ends without one,
#   unless something in it is cancelled on purpose (kill)
IDX = 'function idx(mut n: int) -> int { n += 1; 0 }\nfunction same(n: int) -> int { n }\nfunction two(a: int, b: int) -> void { print(a, b); }\n'
SHUT = 'function shut(q: Mutex<int>, a: int[]) -> int[] lends { a, q } { defer { log("shut"); q.lock() += 1; } lend a }\n'
RELOCK = 'function relock(q: Mutex<int>) -> void { defer { q.lock() += 1; } }\n'
T = {
'two looks': ('scope { spawn { print(xs); }; spawn { print(xs); }; print(xs); }', 1, dict(out=1, dead=0)),
'one change': ('scope { spawn |mut xs| { xs.push(1); }; } print(xs);', 1, dict(out=1, dead=0)),
'two changes': ('scope { spawn |mut n| { n += 1; }; spawn |mut n| { n += 1; }; } print(n);', 0, dict(bad='race')),
'look and change': ('scope { spawn { print(xs); }; xs.push(1); }', 0, dict(bad='race')),
'after await': ('scope { own a = spawn { print(xs); }; await a; xs.push(1); }', 0, dict(out=1)),          # stricter than needed
'loop of spawns': ('n = 2; scope { while (n > 0) { spawn |mut xs| { xs.push(1); }; n -= 1; } }', 0, dict(bad='race')),
'two fields': ('scope { spawn |mut s.a| { s.a.push(1); }; spawn |mut s.b| { s.b.push(2); }; } print(s);', 1, dict(out=1)),
'mutex count': ('own q = Mutex.new(0); scope { spawn { borrow mut c = q.lock(); c += 1; }; spawn { borrow mut c = q.lock(); c += 1; }; } print(q.lock());', 1, dict(out=1, dead=0)),
'mutex, split': ('own q = Mutex.new(0); scope { spawn { own v = q.lock() + 1; q.lock() = v; }; spawn { q.lock() += 1; }; } print(q.lock());', 1, dict(out=2, dead=0)),
'mutex order': ('own q = Mutex.new([0]); scope { spawn { q.lock().push(1); }; spawn { q.lock().push(2); }; } print(q.lock());', 1, dict(out=2, dead=0)),
'await in a lock': ('own q = Mutex.new(0); scope { own a = spawn { q.lock() += 1; 5 }; borrow g = q.lock(); print(await a); }', 1, dict(dead=1)),
'await in a lock, fine': ('own q = Mutex.new(0); scope { own a = spawn { 5 }; borrow mut g = q.lock(); g += await a; } print(q.lock());', 1, dict(out=1, dead=0)),
'lock cycle': ('own p = Mutex.new(0); own q = Mutex.new(0); scope { spawn { borrow a = p.lock(); borrow b = q.lock(); }; spawn { borrow a = q.lock(); borrow b = p.lock(); }; }', 1, dict(dead=1)),
'lock twice': ('own q = Mutex.new(0); borrow a = q.lock(); borrow b = q.lock();', 1, dict(out=1, dead=0, ends="'locked twice'")),
'loaned lock': ('own q = Mutex.new(0); scope { spawn { borrow mut c = grab(q); c += 1; log("io"); c += 1; }; spawn { borrow mut c = grab(q); print(c); }; }', 1, dict(out=2, dead=0)),
'loaned part of a lock': ('own q = Mutex.new(Base { a: [1], b: [], n: 0 }); scope { spawn { borrow mut c = part(q); c.push(1); }; spawn { borrow mut c = part(q); c.push(2); }; } borrow e = part(q); print(e);', 1, dict(out=2, dead=0)),
'lock lent to a task': ('own q = Mutex.new(0); borrow mut g = q.lock(); scope { spawn |mut g| { g += 1; }; } drop g; print(q.lock());', 1, dict(out=1, dead=0)),
'unnamed lock': ('own q = Mutex.new(Base { a: [1], b: [], n: 0 }); scope { spawn { borrow mut c = q.lock().a; c.push(1); }; spawn { borrow mut c = q.lock().a; c.push(2); }; }', 0, dict(bad='race conflict')),
'task local': ('scope { own t = [1]; spawn { print(t); }; }', 0, dict(bad='race dead dangling')),
'own to a task': ('scope { own t = [1]; spawn |own t| { t.push(2); print(t); }; }', 1, dict(out=1)),
'used after give': ('scope { spawn |own xs| { eat(own xs); }; print(xs); }', 0, dict(bad='dead')),
'given twice': ('scope { spawn |own xs| { print(xs); }; spawn |own xs| { print(xs); }; }', 0, dict(bad='dead')),
'detached borrow': ('{ own t = [1]; global_spawn { print(t); }; }', 0, dict(bad='race dead dangling')),
'detached, own': ('global_spawn |own xs| { xs.push(1); print(xs); };', 1, dict(out=1)),
'channel': ('own c: Channel<int[]> = Channel.new(); own t = c.sender(); global_spawn |own xs, own t| { xs.push(3); t.send(own xs); }; own got = await c.receive(); print(got);', 1, dict(out=1, dead=0)),
'sent away': ('own c: Channel<int[]> = Channel.new(); own t = c.sender(); t.send(own xs); print(xs);', 0, dict(bad='dead')),
'two senders': ('own c: Channel<int[]> = Channel.new(); own t = c.sender(); own u = c.sender(); global_spawn |own t| { t.send([1]); }; global_spawn |own u| { u.send([2]); }; print(await c.receive(), await c.receive());', 1, dict(out=2, dead=0)),
'nobody sends': ('own c: Channel<int[]> = Channel.new(); own t = c.sender(); print(await c.receive());', 1, dict(dead=1)),
'message, two owners': ('own c: Channel<int[]> = Channel.new(); own t = c.sender(); scope { spawn { borrow v = xs; t.send(v); }; } own got = await c.receive(); print(got);', 0, dict(bad='two-owners')),
'nested scopes': ('scope { own t = [1]; scope { spawn { print(t); }; spawn { print(t); }; } t.push(2); spawn |own t| { print(t); }; }', 1, dict(out=1)),
'scope in a task': ('scope { spawn |mut xs| { scope { spawn |mut xs| { xs.push(1); }; } xs.push(2); }; } print(xs);', 1, dict(out=1)),
'scope in a function': ('scope { spawn |mut s| { print(fan(mut s)); }; } print(s);', 1, dict(out=1)),
'sibling awaits': ('scope { own a = spawn { [1] }; spawn |own a| { own v = await a; v.push(2); print(v); }; }', 1, dict(out=1)),
'defer in a task': ('scope { spawn |mut xs| { defer { xs.push(9); } xs.push(8); }; } print(xs);', 1, dict(out=1)),
'defer before the wait': ('scope { defer { xs.push(1); } spawn { print(xs); }; }', 0, dict(bad='race')),
'lend with cleanup': ('borrow mut c = open(mut s); scope { spawn |mut c| { c.push(5); }; } drop c; print(s);', 1, dict(out=1)),
'lend in a task': ('scope { spawn |mut s| { borrow mut c = open(mut s); c.push(5); log("io"); c.push(6); }; } print(s);', 1, dict(out=1)),
'throw in a task': ('{ scope { spawn { throw "t"; }; spawn |mut xs| { xs.push(1); }; } } catch { print(xs); }', 1, dict(out=1)),
'throw through await': ('{ scope { own a = spawn { throw "t"; }; await a; } } catch { log("c"); }', 1, dict(out=1)),
'throw cancels': ('{ scope { spawn |mut xs| { xs.push(1); log("io"); xs.push(2); }; throw "e"; } } catch { print(xs); }', 1, dict(out=3)),
'throw in a lock': ('own q = Mutex.new(0); { scope { spawn { borrow mut g = q.lock(); g += 1; throw "t"; }; } } catch { print(q.lock()); }', 1, dict(out=1, dead=0)),
'cancel a lock waiter': ('own q = Mutex.new(0); { borrow g = q.lock(); scope { spawn { q.lock() += 1; }; throw "e"; } } catch { print(q.lock()); }', 1, dict(out=1, dead=0)),
'given before a throw': ('{ eat(own xs); throw "e"; } catch { print(xs); }', 0, dict(bad='dead')),
'given, maybe': ('{ log("a"); eat(own xs); xs = [3]; log("b"); } catch { print(xs); }', 0, dict()),
'cancel anywhere': ('scope { spawn |mut xs| { defer { xs.push(9); log("d"); } xs.push(1); log("io"); xs.push(2); }; }', 1, dict(bad=''), dict(kill=1)),
'cancel, lock and loan': ('own q = Mutex.new(0); scope { spawn { borrow mut c = grab(q); c += 1; log("io"); c += 1; }; spawn { q.lock() += 1; }; }', 1, dict(bad='', dead=0), dict(kill=1)),
'cancel an open loan': ('scope { spawn |mut s| { borrow mut c = open(mut s); log("io"); c.push(6); }; } print(s);', 1, dict(bad=''), dict(kill=1)),
'catch inside a scope': ('scope { { spawn |mut xs| { xs.push(3); }; throw "e"; } catch { print(xs); } }', 0, dict(bad='race')),
'catch inside a scope, if': ('scope { { if (n < 1) { spawn |mut xs| { xs.push(3); }; throw "e"; } } catch { print(xs); } }', 0, dict(bad='race')),
'catch around a scope': ('{ scope { spawn |mut xs| { xs.push(3); }; throw "e"; } } catch { print(xs); }', 1, dict()),
'whole object, one field listed': ('scope { spawn |mut s.a| { print(s); }; s.b.push(1); }', 0, dict(bad='race')),
'whole object, one field listed, alone': ('scope { spawn |mut s.a| { s.a.push(1); print(s); }; }', 0, dict(out=1)),
'one task per element': ('own ps = [[1], [2], [3]]; scope { for (own p in ps) { spawn |own p| { p.push(0); print(p); }; } }', 1, dict(out=1, dead=0)),
'borrowed loop variable': ('own ps = [[1], [2]]; scope { for (borrow p in ps) { spawn { print(p); }; } }', 0, dict()),
'looks spawned in a loop': ('own i = 3; scope { while (i > 0) { spawn { print(xs, i); }; i -= 1; } }', 1, dict(out=1, dead=0)),
'global, looked at': (GLOBALS + 'scope { spawn { print(g); }; global_spawn { print(g.a); }; borrow v = peek(); print(v); }', 1, dict(out=1, dead=0)),
'global Mutex': (GLOBALS + 'global_spawn { gm.lock() += 1; }; scope { spawn { gm.lock() += 1; }; } gm.lock() += 1;', 1, dict(out=1, dead=0)),
'global, changed': (GLOBALS + 'scope { spawn { g.a.push(1); }; print(g); }', 0, dict(bad='race')),
'global, borrow mut': (GLOBALS + 'global_spawn { borrow mut v = g.a; v.push(1); }; global_spawn { borrow mut v = g.a; v.push(2); };', 0, dict(bad='race')),
'global, given away': (GLOBALS + 'eat(own g.a);', 0, dict()),
'global, dropped': (GLOBALS + 'global_spawn { print(g); }; drop g;', 0, dict(bad='race dead')),
'own capture, name refilled': ('scope { spawn |own xs| { print(xs); }; xs = [9]; }', 0, dict(bad='dead')),
'refilled, own shares the variable': ('scope { spawn |own xs| { print(xs); }; xs = [9]; }', 0, dict(bad='race'), dict(mut=('own-shares',))),
'own capture, name hidden': ('scope { spawn |own xs| { print(xs); }; own xs = [9]; print(xs); }', 1, dict(out=1)),
'hidden, own shares the variable': ('scope { spawn |own xs| { print(xs); }; own xs = [9]; print(xs); }', 1, dict(out=1), dict(mut=('own-shares',))),
'hidden, and reuses the variable': ('scope { own t = [1]; spawn |own t| { print(t); }; own t = [9]; print(t); }', 2, dict(bad='race dead'), dict(mut=('hide-shares',))),
'defer, then give, then error': ('own t = [1, 2]; defer { print(t); } own u = risky(own t);', 0, dict(bad='dead')),
'defer, then give and hide': ('own t = [1, 2]; defer { print(t); } own t = slow(own t);', 0, dict()),
'defer, then give, cancelled await': ('own f = global_spawn { log("io"); [1] }; own t = [1]; defer { print(t); } eat(own t); own u = await f;', 0, dict(bad='dead')),
'defer gives its own name': ('own t = [1, 2]; defer { eat(own t); } t.push(3); own u = risky([1, 2]);', 1, dict(out=1), dict(kill=1)),
'defer under a loan': ('borrow b = open(mut s); defer { print(s); } log("io"); drop b;', 0, dict(bad='conflict'), dict(kill=1)),
'defer drops, then catch': ('{ defer { drop xs; } throw "e"; } catch { print(xs); }', 0, dict(bad='dead')),
'defer drops in a branch, then catch': ('{ if (n < 1) { defer { drop xs; } throw "e"; } } catch { print(xs); }', 0, dict(bad='dead')),
'defer awaits': ('scope { own f = spawn { log("io"); [1] }; defer { own v = await f; print(v); } log("io"); }', 1, dict(bad=''), dict(kill=1)),
'program ends early': ('global_spawn |own xs| { defer { log("d"); } log("io"); print(xs); };', 2, dict(bad='outlived'), dict(mut=('exit-early',))),
'program waits': ('global_spawn |own xs| { defer { log("d"); } log("io"); print(xs); };', 1, dict(out=1, dead=0)),
'defer fails at a catch, task looks': ('own m = Mutex.new(0); borrow mut z = m.lock(); scope { { spawn { print(s.a); }; defer { m.lock() += 1; } } catch { s.a.push(6); } }', 0, dict(bad='race')),
'same, the catch only looks': ('own m = Mutex.new(0); borrow mut z = m.lock(); scope { { spawn { print(s.a); }; defer { m.lock() += 1; } } catch { print(s.a); } }', 1, dict()),
'waiting cleanup fails at a drop': ('function shut(q: Mutex<int>, a: int[]) -> int[] lends { a, q } { defer { q.lock() += 1; } lend a }\nown m = Mutex.new(0); borrow mut z = m.lock(); scope { { borrow w = shut(m, xs); spawn { print(s.a); }; drop w; } catch { s.a.push(6); } }', 0, dict(bad='race')),
'inner scope fails at its end': ('scope { { spawn { print(s.a); }; scope { spawn { throw "x"; }; } } catch { s.a.push(6); } }', 0, dict(bad='race')),
'background, waits for ever': ('own c: Channel<int[]> = Channel.new(); global_spawn |own c| { print(await c.receive()); };', 1, dict(dead=1)),
'spawn, no scope': ('spawn { print(xs); };', 0, dict()),
'closure that scopes': ('borrow mut go = () -> |mut xs| { scope { spawn |mut xs| { xs.push(1); }; } }; go(); go(); drop go; print(xs);', 1, dict(out=1)),
'cleanup fails at the end': ('own q = Mutex.new(0); borrow g = q.lock(); defer { q.lock() += 1; }', 1, dict(ends="'locked twice'")),
'cleanup fails in a function': (RELOCK + 'own q = Mutex.new(0); borrow g = q.lock(); { relock(q); } catch { print(xs); }', 1, dict(logs='caught locked twice|[1,2]')),
'cleanup fails in a closure': ('own q = Mutex.new(0); borrow g = q.lock(); borrow f = () -> { defer { q.lock() += 1; } }; { f(); } catch { print(xs); }', 1, dict(logs='caught locked twice|[1,2]')),
'cleanup fails in one order': (RELOCK + 'own q = Mutex.new(0); scope { spawn { q.lock() += 1; }; own z = q.lock() + 0; if (z > 0) { borrow g = q.lock(); { relock(q); } catch { print(xs); } } else { relock(q); print(xs); } }', 1, dict(out=2, dead=0)),
'list of borrows to a closure': ('borrow f = (x: int[][]) -> { print(x); }; f([xs]); xs.push(1);', 1, dict(logs='[[1,2]]')),
'list of borrows, closure throws': ('borrow f = (x: int[][]) -> { throw "e"; }; { f([xs]); } catch { xs.push(1); }', 1, dict(logs="caught 'e'")),
'list of borrows, next argument throws': ('borrow f = (x: int[][], y: int[]) -> { print(x, y); }; { f([xs], risky([1, 2])); } catch { xs.push(1); }', 1, dict(logs="caught 'risky'")),
'loan to a closure': ('borrow f = (x: int[]) -> { log("body"); print(x); }; f(lent(xs));', 1, dict(logs="'body'|[1,2]|'over'")),
'loan to print': ('print(lent(xs));', 1, dict(logs="[1,2]|'over'")),
'loaned lock to a closure': ('own q = Mutex.new(Base { a: [1], b: [], n: 0 }); borrow f = (x: int[]) -> { print(x); }; scope { spawn { f(part(q)); }; spawn { borrow mut c = part(q); c.push(1); }; }', 1, dict(out=2, dead=0)),
'part of a lock to a function': ('own q = Mutex.new(Base { a: [1], b: [], n: 0 }); scope { spawn { pushes(mut q.lock().a, 7); }; spawn { q.lock().a.push(2); }; } print(q.lock());', 1, dict(out=2, dead=0)),
'cloned list, cloned handle': ('own q = Mutex.new(0); own h = q.clone(); own ys = xs.clone(); scope { spawn |mut xs| { xs.push(3); h.lock() += 1; }; ys.push(4); print(ys); } print(xs, q.lock());', 1, dict(logs='[1,2,4]|[1,2,3] 1')),
'argument changed by a later one': ('function grow(mut a: int[]) -> int { a.push(3); a.length() }\nborrow f = (x: int[], y: int) -> { print(x, y); }; f(xs, grow(mut xs)); print(xs, grow(mut xs));', 1, dict(logs='[1,2,3] 3|[1,2,3,3] 4')),
# the index of an argument is worked out in its turn, and only once
'index, then a later argument: print': (IDX + 'print(xs[idx(mut n)], same(n)); print(n);', 1, dict(logs='1 1|1')),
'index, then a later argument: function': (IDX + 'two(xs[idx(mut n)], same(n)); print(n);', 1, dict(logs='1 1|1')),
'index, then a later argument: closure': (IDX + 'borrow f = (a: int, b: int) -> { print(a, b); }; f(xs[idx(mut n)], same(n)); print(n);', 1, dict(logs='1 1|1')),
'index in front of a method': (IDX + 'class W { l: int[] function len(self) -> int { self.l.length() } }\nown ws = [W { l: [1] }]; print(ws[idx(mut n)].len()); print(n);', 1, dict(logs='1|1')),
'index in a list of borrows': (IDX + 'borrow b = [xs[idx(mut n)]]; print(b, n);', 1, dict(logs='[1] 1')),
'element removed by a later argument': ('own l = [[1], [2]]; print(l[0], l.remove(0)); own k = [[1]]; { print(k[0], k.remove(0)); } catch { print(l); }', 1, dict(logs='[2] [1]|caught no such element|[[2]]')),
# cleanup that fails: the rest still runs, and the newest error comes out
'cleanup fails during an error': (RELOCK + 'own q = Mutex.new(0); borrow g = q.lock(); { defer { log("last"); } defer { relock(q); } throw "e"; } catch { print(xs); }', 1, dict(logs="'last'|caught locked twice|[1,2]")),
'two cleanups fail': (RELOCK + 'own q = Mutex.new(0); borrow g = q.lock(); { defer { risky([1, 2]); } defer { relock(q); } log("a"); } catch { print(xs); }', 1, dict(logs="'a'|caught 'risky'|[1,2]")),
'two loans to one call fail to end': (SHUT + 'own q = Mutex.new(0); borrow g = q.lock(); { print(shut(q, xs), shut(q, ys)); } catch { xs.push(3); ys.push(5); print(xs, ys); }', 1, dict(logs="[1,2] [4]|'shut'|'shut'|caught locked twice|[1,2,3] [4,5]")),
'cleanup fails during a cancel': ('own q = Mutex.new(0); own c: Channel<int> = Channel.new(); own t = c.sender(); { scope { spawn { { borrow g = q.lock(); defer { q.lock() += 1; } print(await c.receive()); } catch { log("caught inside"); } log("after"); }; throw "e"; } } catch { print(xs); }', 1, dict(logs="caught 'e'|[1,2]", task='')),
# an error nobody awaited comes out, however the scope is left
'task fails, scope left by a lend': ('function f(a: int[]) -> int[] lends { a } { scope { defer { log("d"); } spawn { throw "t"; }; if (a.length() > 0) { lend a } } lend a }\n{ borrow b = f(xs); print(b); } catch { xs.push(3); print(xs); }', 1, dict(logs="'d'|caught 't'|[1,2,3]")),
}
def main():
    fail = 0
    for name, (src, ok, want, *opt) in T.items():
        opt = opt[0] if opt else {}; e = errs(src); why = []
        if bool(e) == bool(ok): why.append(f'checker says {e}')
        p = prog(src); rs = [explore(p, VALS, full=f, soft=True, **opt) for f in (True, False)]
        rs.append(explore(p, VALS, full=False, soft=True, cache=False, limit=60000, **opt)) if rs[1].paths < 3000 else None
        for r in rs:
            kinds = {k for k, _ in r.bads}
            if r.stops and (ok or not (r.bads or r.outcomes)): why.append('stopped: ' + r.why)          # an accepted program must run to its end in every schedule
            if r.cut: why.append('cut')
            if ok == 1 and kinds: why.append(f'BAD {r.bads}')
            if want.get('bad') and not kinds & set(want['bad'].split()): why.append(f'wanted {want["bad"]}, saw {kinds}')
            if 'out' in want and len(r.outcomes) != want['out']: why.append(f'{len(r.outcomes)} outcomes')
            for key, task in ('logs', 'm'), ('task', 'm.1'):               # what the main task and the first one it started wrote
                if key in want and {'|'.join(dict(o[1]).get(task, ())) for o in r.outcomes} != {want[key]}: why.append(f'{key} {[o[1] for o in r.outcomes]}')
            ended = {dict(o[0])['failed'] for o in r.outcomes}
            if ended != {want['ends']} if 'ends' in want else ok == 1 and not opt.get('kill') and ended - {''}: why.append(f'ends {[o[0][-1] for o in r.outcomes]}')
            if (ok or 'dead' in want) and bool(r.deadlocks) != bool(want.get('dead')): why.append(f'deadlocks {list(r.deadlocks)}')
        if any(set(r.outcomes) != set(rs[0].outcomes) or set(r.deadlocks) != set(rs[0].deadlocks) for r in rs[1:]) and not rs[0].bads or len({bool(r.bads) for r in rs}) > 1: why.append('modes disagree')
        fail += bool(why); print('FAIL' if why else 'ok  ', name.ljust(24), f'{rs[0].states:5} states {rs[0].paths:9} schedules | fast {rs[1].states:4}', *why[:2])
    print(f'{len(T)} programs, {fail} wrong'); return fail
if __name__ == '__main__': sys.exit(bool(main()))
