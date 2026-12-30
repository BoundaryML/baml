"""Run every snippet of ownership.md. Snippets without `// error` must run clean; snippets with one should mostly really fail."""
import sys
from doc_test import blocks, PRE
from interp import execute
L = lambda n: {'_': 'Lamb', 'name': n}
G = lambda: dict(fuel=[1, 2, 3], spare=[4, 5], lamb=L('a'), lambs=[L('b'), L('c')],
                 rocket={'_': 'Rocket', 'crew': [L('d'), L('e')], 'name': 'g'}, stage=2, thrust=0)
def main():
    bad = real = err = 0
    for sec, line, src in blocks():
        g = G()
        for l in src.split('\n'):
            if l.startswith('own '):
                n = l.split()[1]
                if n not in l.split('=', 1)[1]: g.pop(n, None)
        rs = [r for r in (execute(PRE, src, g, late) for late in (False, True)) if r]
        if '// error' in src: err += 1; real += bool(rs); print('error snippet', line, rs[:1]) if '-v' in sys.argv else 0
        elif rs: bad += 1; print('DIFF', sec, line, rs[0]); print(src)
    print(f'clean snippets that misbehave: {bad}; error snippets that really go wrong when run anyway: {real}/{err}')
    return bad
if __name__ == '__main__': sys.exit(bool(main()))
