"""The statement set for `all small programs`. `scope {` and `{` open a block, `}` lines close it, the end closes the rest."""
SPAWN = '''spawn { print(xs); };
spawn |mut xs| { xs.push(3); };
spawn |own xs| { xs.push(4); print(xs); };
spawn |mut n| { n += 1; };
spawn { borrow mut g = m.lock(); g += 1; log("io"); g += 1; };
spawn { own v = m.lock() + 1; m.lock() = v; };
spawn { borrow mut c = part(k); c.push(1); };
spawn { tx.send([7]); };
spawn { throw "t"; };
spawn { print(b); };
spawn |mut xs| { defer { xs.push(9); } log("io"); xs.push(8); };
spawn |own t| { print(t); };
spawn { print(t); };
spawn |mut b| { b.push(5); };
spawn |mut xs| { scope { spawn |mut xs| { xs.push(6); }; print(n); } xs.push(7); };
global_spawn |own xs, own tx| { tx.send(own xs); };
global_spawn |own m| { m.lock() += 1; };
own f = spawn { log("io"); [n] };
own f = spawn |own xs| { xs.push(4); xs };'''.split('\n')
REST = '''scope {
}
{
} catch { print(xs); }
print(await f);
own t = await r.receive();
tx.send([1]);
xs.push(1);
print(xs);
n += 1;
own t = [1, 2];
t = [2];
eat(own t);
own t = risky(own t);
borrow mut g = m.lock();
g += 1;
drop g;
borrow mut b = xs;
borrow b = xs;
borrow b = [xs, xs];
borrow b = [mut xs];
borrow mut b = open(mut s);
drop b;
print(s);
defer { xs.push(1); }
defer { m.lock() += 1; }
defer { print(t); }
throw "e";'''.split('\n')
ALPHA = SPAWN + REST
CORE = [a for a in ALPHA if a in ('spawn { print(xs); };', 'spawn |mut xs| { xs.push(3); };', 'spawn { borrow mut g = m.lock(); g += 1; log("io"); g += 1; };',
        'spawn { borrow mut c = part(k); c.push(1); };', 'spawn |mut xs| { defer { xs.push(9); } log("io"); xs.push(8); };', 'spawn |own t| { print(t); };', 'spawn |mut b| { b.push(5); };',
        'global_spawn |own xs, own tx| { tx.send(own xs); };', 'own f = spawn |own xs| { xs.push(4); xs };', 'scope {', '}', '{', '} catch { print(xs); }', 'print(await f);', 'own t = await r.receive();',
        'xs.push(1);', 'own t = [1, 2];', 'own t = risky(own t);', 'borrow mut g = m.lock();', 'drop g;', 'borrow mut b = open(mut s);', 'drop b;', 'defer { print(t); }', 'throw "e";')]

# errors and cancels arriving at an `await` (or lock, or IO) while a `defer` is pending
AWAIT = '''scope {
}
{
} catch { print(xs); }
own t = [1, 2];
own t = await f;
own t = slow(own t);
own t = risky(own t);
own u = await f;
own u = await r.receive();
t.push(await e);
eat(own t);
eat(await f);
drop t;
borrow b = t;
borrow mut b = open(mut s);
borrow mut g = m.lock();
own f = spawn { log("io"); [n] };
own f = spawn |own t| { log("io"); t.push(0); t };
own f = spawn |own t| { defer { t.push(0); } own w = await r.receive(); w };
own e = spawn |own f| { defer { log("d"); } own w = await f; defer { print(w); } w.length() };
own e = spawn { borrow mut g = m.lock(); defer { g += 1; } log("io"); 1 };
defer { print(t); }
defer { eat(own t); }
defer { t.push(await e); }
defer { own w = await f; print(w); }
defer { m.lock() += 1; }
defer { print(b); }
defer { tx.send([7]); }
tx.send([7]);
throw "e";'''.split('\n')

def twice(p, AL):
    """a name declared twice for no reason. Hiding a name on purpose (`own t = slow(own t);`) is fine"""
    ns = [AL[x].split('=')[0].split()[-1] for x in p if AL[x].split()[0] in ('own', 'borrow') and 'own t)' not in AL[x] and AL[x] != 'own t = await f;']
    return len(ns) != len(set(ns))

def shape(p, AL):
    """'' if the braces make sense, else why not"""
    st = []
    for i in p:
        a = AL[i]
        if a.startswith('}'):
            if not st: return 'close'
            o = st.pop()
            if o == '{' and a == '}' or o != '{' and a != '}': return 'close'
        elif a.endswith('{'): st.append(a)
    return ''.join('}' if o != '{' else '} catch { print(xs); }' for o in reversed(st)) or ' '

def text(p, AL):
    e = shape(p, AL)
    return None if e == 'close' else '\n'.join(AL[i] for i in p) + '\n' + e.strip()
