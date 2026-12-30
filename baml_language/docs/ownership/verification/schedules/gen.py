"""Larger random programs: nested scopes, tasks in tasks, futures passed around, locks, channels, loans with cleanup, errors."""
A, I, S, MI, MS, CH, TX, F, FI = 'A', 'I', 'S', 'MI', 'MS', 'CH', 'TX', 'F', 'FI'
START_ENV = {'xs': A, 'ys': A, 'n': I, 's': S, 'm': MI, 'k': MS, 'r': CH, 'tx': TX, 'g': S, 'gm': MI}


class Gen:
    def __init__(g, r, plain=False, focus=False): g.r, g.k, g.plain, g.focus = r, 0, plain, focus          # plain: no Mutex, channel, detached task, error
    def fresh(g): g.k += 1; return f'v{g.k}'
    def pick(g, env, ty):
        ns = [n for n, t in env.items() if t == ty]
        if ty == A: ns += [f'{n}.{f}' for n, t in env.items() if t == S for f in 'ab']
        if ty == I: ns += [f'{n}.n' for n, t in env.items() if t == S]
        if not ns: return None
        return g.r.choice(ns[-3:] if g.r.random() < .5 else ns)

    def simple(g, env):
        """(text, {place: mode}, {new name: type})"""
        r = g.r; a, a2, i, s, m, k, ch, tx, f, fi = (g.pick(env, t) for t in (A, A, I, S, MI, MS, CH, TX, F, FI)); d = r.randrange(9); v = g.fresh(); w = r.choice([n for n, t in env.items() if t in (A, I, S, F)] or [None]); h = r.choice([n for n, t in env.items() if t == A] or [None])
        c = [(f'print({a});', {a: 'look'}, {}), (f'{a}.push({d});', {a: 'mut'}, {}), (f'{a}.push({d});', {a: 'mut'}, {}), (f'{i} += 1;', {i: 'mut'}, {}), (f'print({i});', {i: 'look'}, {}),
             (f'eat(own {a});', {a: 'own'}, {}), (f'pushes(mut {a}, {d});', {a: 'mut'}, {}), (f'print({s});', {s: 'look'}, {}), (f'print(fan(mut {s}));', {s: 'mut'}, {}),
             (f'own {v} = [{d}];', {}, {v: A}), (f'own {v} = {a}.copy();', {a: 'look'}, {v: A}), (f'own {v} = {a};', {a: 'own'}, {v: A}), (f'{a} = slow(own {a2});', {a: 'mut', a2: 'own'}, {}), (f'own {h} = slow(own {h});', {h: 'own'}, {h: A}), (f'own {h} = [{d}];', {}, {h: A}), (f'{a} = [{d}];', {a: 'mut'}, {}),
             (f'borrow mut {v} = {a};', {a: 'mut'}, {v: A}), (f'borrow {v} = {a};', {a: 'look'}, {v: A}), (f'borrow mut {v} = open(mut {s});', {s: 'mut'}, {v: A}), (f'borrow {v} = lent({a});', {a: 'look'}, {v: A}),
             (f'drop {w};', {w: 'own'}, {}), (f'drop {w};', {w: 'own'}, {}), (f'log("io");', {}, {}), ('borrow %s = peek();' % v, {}, {v: A}),
             (f'defer {{ {a}.push({d}); }}', {a: 'mut'}, {}), (f'defer {{ print({a}); }}', {a: 'look'}, {}), (f'if ({i} > {r.randrange(2)}) {{ {a}.push({d}); }}', {i: 'look', a: 'mut'}, {}),
             (f'own {v} = await {f};', {f: 'own'}, {v: A}), (f'own {v} = await {f};', {f: 'own'}, {v: A}), (f'{i} += await {fi};', {fi: 'own', i: 'mut'}, {}), (f'print(await {fi});', {fi: 'own'}, {})]
        if not g.plain:
            c += [(f'{m}.lock() += 1;', {m: 'look'}, {}), (f'borrow mut {v} = {m}.lock();', {m: 'look'}, {v: I}), (f'borrow mut {v} = {m}.lock();', {m: 'look'}, {v: I}), (f'print({m}.lock());', {m: 'look'}, {}),
                  (f'own {v} = {m}.lock() + 1;', {m: 'look'}, {v: I}), (f'{m}.lock() = {i};', {m: 'look', i: 'look'}, {}), (f'borrow mut {v} = grab({m});', {m: 'look'}, {v: I}),
                  (f'borrow mut {v} = part({k});', {k: 'look'}, {v: A}), (f'borrow mut {v} = {k}.lock();', {k: 'look'}, {v: S}), (f'borrow mut {v} = {k}.lock();', {k: 'look'}, {v: S}), (f'{k}.lock().a.push({d});', {k: 'look'}, {}),
                  (f'defer {{ {m}.lock() += 1; }}', {m: 'look'}, {}), (f'{tx}.send(own {a});', {tx: 'look', a: 'own'}, {}), (f'{tx}.send([{d}]);', {tx: 'look'}, {}), (f'own {v} = {ch}.sender();', {ch: 'look'}, {v: TX}),
                  (f'own {v} = await {ch}.receive();', {ch: 'look'}, {v: A}), (f'own {h} = risky(own {h});', {h: 'own'}, {h: A}), (f'own {v} = risky(own {a});', {a: 'own'}, {v: A}), (f'throw "e{d}";', {}, {}), (f'own {v} = {m};', {m: 'look'}, {v: MI}), (f'own {v} = Mutex.new({d});', {}, {v: MI})]
        if g.focus:
            if r.random() < .9: c = [t for t in c if 'receive' not in t[0]]
        if g.focus:                                              # awaits, and defers that are pending meanwhile
            fs = [n for n, t in env.items() if t == F]
            c += [(f'defer {{ own {v} = await {f}; print({v}); }}', {f: 'own'}, {}), (f'defer {{ eat(own {h}); }}', {h: 'own'}, {}), (f'own {h} = await {f};', {f: 'own'}, {h: A}), (f'eat(await {f});', {f: 'own'}, {}),
                  (f'{a}.push(await {fi});', {fi: 'own', a: 'mut'}, {}), (f'{i} += await {fi};', {fi: 'own', i: 'mut'}, {})]
            hot = [t for t in c if 'None' not in t[0] and ('await' in t[0] or 'defer' in t[0])]
            if hot and r.random() < .55:
                aw = [t for t in hot if 'await' in t[0]]; return r.choice(aw if aw and r.random() < .6 else hot)
        while True:
            t = r.choice(c)
            if 'None' not in t[0]: return t

    def seq(g, env, n, depth):
        env = dict(env); mine, out, uses = set(), [], {}
        for _ in range(n):
            t, us, new = g.stmt(env, depth); out.append(t)
            us = {p: m for p, m in us.items() if p.split('.')[0] not in ('g', 'gm')}      # globals are not captured
            for p, m in us.items():
                if p.split('.')[0] not in mine and (p not in uses or m != 'look' and uses[p] != 'own'): uses[p] = m
            for p, m in us.items():
                if m == 'own' and '.' not in p and g.r.random() < .9: env.pop(p, None)
            env.update(new); mine |= set(new)
        return ' '.join(out), uses

    def stmt(g, env, depth):
        r = g.r; q = r.random()
        if depth <= 0 or q < .5: return g.simple(env)
        if q < .85:
            body, us = g.seq({n: t for n, t in env.items()}, r.choice((1, 1, 2, 2, 3)), depth - 1)
            det = not g.plain and r.random() < .15; cs = {}
            for p, m in us.items():
                if det and r.random() < .95: cs[p.split('.')[0]] = 'own'
                elif m == 'own' or m == 'look' and r.random() < .1: cs[p.split('.')[0]] = 'own'
                elif m == 'mut' and r.random() < .97: cs[p] = 'mut'
            cs = {p: m for p, m in cs.items() if not ('.' in p and p.split('.')[0] in cs)}
            cap = '|' + ', '.join(f'{m} {p}' for p, m in cs.items()) + '| ' if cs else ''
            res, ty = r.choice((('', None), ('', None), ('[1]', F), ('2', FI)) if not g.focus else (('', None), ('[1]', F), ('[1]', F), ('2', FI)))
            uses = {p.split('.')[0] if cs.get(p.split('.')[0]) else p: cs.get(p.split('.')[0]) or m for p, m in us.items()}
            v = g.fresh(); sp = f'spawn {"detached " if det else ""}{cap}{{ {body} {res} }};'
            return (f'own {v} = {sp}', uses, {v: ty}) if ty else (sp, uses, {})
        b, us = g.seq(env, r.choice((2, 3, 3, 4)), depth - 1)
        if q < .95 or g.plain: return f'scope {{ {b} }}', us, {}
        c, u2 = g.seq(env, 1, 0); return f'{{ {b} }} catch {{ {c} }}', {**u2, **us}, {}


def program(r, ok, size, plain=False, focus=False):
    """statements are added one at a time and kept only while the checker accepts the program"""
    g = Gen(r, plain, focus); env = dict(START_ENV); lines, stack = [], []
    if plain: env = {n: t for n, t in env.items() if t in (A, I, S)}
    for _ in range(size * 5):
        if len(lines) >= size: break
        q = r.random(); save = g.k; old = (list(lines), list(stack), dict(env))
        if q < .14 and len(stack) < 3 or not stack and q < .5: stack.append(('scope', dict(env))); lines.append('scope {')
        elif q < .18 and stack: _, e = stack.pop(); lines.append('}'); env = {n: t for n, t in env.items() if n in e}
        else:
            t, us, new = g.stmt(env, 2)
            lines.append(t); env.update(new)
            for p, m in us.items():
                if m == 'own': env.pop(p, None) if r.random() < .8 else None
        if not ok('\n'.join(lines) + '\n' + '}' * len(stack)): lines, stack, env = old
    return lines, '}' * len(stack)
