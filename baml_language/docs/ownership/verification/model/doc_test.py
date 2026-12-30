"""Every ```baml block in ownership.md is checked. Lines commented `// error` must be exactly the lines rejected."""
import re, sys, os
from checker import Checker
from syntax import P
H = os.path.dirname(os.path.abspath(__file__))
PRE = open(H + '/prelude.baml').read()
A, C = ('arr', ('int',)), ('arr', ('Item',))
GLOBALS = dict(prices=A, sale=A, item=('Item',), new_items=C, cart=('Cart',), quantity=('int',), total=('int',))

def blocks():
    sec, out, cur, start = '', [], None, 0
    for i, l in enumerate(open(H + '/../../ownership.md').read().split('\n'), 1):
        if cur is None:
            if l.startswith('## '): sec = l[3:]
            if l == '```baml': cur, start = [], i
        elif l == '```': out.append((sec, start, '\n'.join(cur))); cur = None
        else: cur.append(l)
    return out

def declared(src):
    return set()

def run(src, off=()):
    g = dict(GLOBALS)
    for m in re.finditer(r'^own (\w+) =', src, re.M):          # the snippet declares it itself
        rhs = src[m.end():].split('\n')[0]
        if not re.search(r'\b%s\b' % m.group(1), rhs): g.pop(m.group(1), None)
    return Checker(src, PRE, off).check(g)

if __name__ == '__main__':
    bad = n = ne = 0
    for sec, start, src in blocks():
        want = {i for i, l in enumerate(src.split('\n'), 1) if '// error' in l}
        n += 1; ne += len(want)
        try: got = run(src)
        except Exception as e:
            bad += 1; print(f'CRASH {sec} (line {start}): {type(e).__name__} {e}')
            if '-v' in sys.argv: raise
            continue
        if {l for l, _, _ in got} != want:
            bad += 1; print(f'DIFF  {sec} (line {start}) want {sorted(want)} got {got}\n' + src)
    print(f'{n} snippets, {ne} expected errors, {bad} mismatches')
    sys.exit(bool(bad))
