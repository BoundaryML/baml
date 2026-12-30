"""How the number of workers changes what can happen, on small programs. Policies: when a task gives up its worker
  always    at every await, lock, receive, IO and scope end, even if it need not wait
  block     only when it really has to wait (and at IO)
  blocking  like `block`, but waiting for a lock keeps the worker (a lock that is not written for tasks)"""
from base import *
T = {
 'no shared changes': 'scope { spawn |mut xs| { xs.push(1); }; spawn { print(ys); }; spawn |mut s| { print(fan(mut s)); }; }',
 'two short locks': 'scope { spawn { own v = m.lock() + 1; m.lock() = v; }; spawn { m.lock() += 1; }; }',
 'sends': 'own t = r.sender(); own u = r.sender(); spawn detached |own t| { t.send([1]); t.send([2]); }; spawn detached |own u| { u.send([3]); }; print(await r.receive(), await r.receive(), await r.receive());',
 'error in the scope': '{ scope { spawn |mut xs| { xs.push(1); log("io"); xs.push(2); }; throw "e"; } } catch { print(xs); }',
 'await in a lock': 'scope { own f = spawn { log("io"); 5 }; spawn { borrow mut c = m.lock(); c += 1; log("io"); c += 1; }; spawn { m.lock() += 1; }; borrow mut c = m.lock(); c += await f; }',
 'lock held, others wait': 'scope { spawn { borrow mut c = m.lock(); log("io"); c += 1; }; spawn { m.lock() += 1; }; }',
 'two-lock cycle': 'own p = Mutex.new(0); scope { spawn { borrow a = p.lock(); borrow b = m.lock(); }; spawn { borrow a = m.lock(); borrow b = p.lock(); }; }',
}
def main():
    for n, s in T.items():
        assert not errs(START + s), errs(START + s); P = prog(START + s); b = explore(P, VALS, soft=True, cv=True)
        print(f'{n}: unlimited workers {len(b.outcomes)} outcomes, deadlock {"possible" if b.deadlocks else "no"}')
        for pol in ('always', 'block', 'blocking'):
            rs = [explore(P, VALS, soft=True, workers=N, policy=pol, limit=50000) for N in (1, 2, 3)]
            assert not any(r.cut or r.bads or set(r.outcomes) - set(b.outcomes) for r in rs)
            print(f'    {pol:9}' + '  '.join(f'{N}: {len(r.outcomes)}{" +deadlock" if r.deadlocks else ""}' for N, r in zip((1, 2, 3), rs)))
if __name__ == '__main__': main()
