"""Run every snippet of ownership.md. Snippets without `// error` must run clean; snippets with one should mostly really fail.
The interpreter lacks a few things, such as channels; snippets that need them are counted apart. -v shows everything."""
import sys
from doc_test import blocks, PRE
from interp import execute, Unsupported
L = lambda n: {'_': 'Item', 'name': n}
G = lambda: dict(prices=[1, 2, 3], sale=[4, 5], item=L('a'), new_items=[L('b'), L('c')],
                 cart={'_': 'Cart', 'items': [L('d'), L('e')], 'customer': 'g'}, quantity=2, total=0)
def main():
    bad = real = err = 0; skipped = []
    for sec, line, src in blocks():
        g = G()
        for l in src.split('\n'):
            if l.startswith('own '):
                n = l.split()[1]
                if n not in l.split('=', 1)[1]: g.pop(n, None)
        try: rs = [r for r in (execute(PRE, src, g, late) for late in (False, True)) if r]
        except Unsupported as x: skipped.append('// error' in src); print('not run', sec, line, x) if '-v' in sys.argv else 0; continue
        if '// error' in src: err += 1; real += bool(rs); print('error snippet', line, rs[:1]) if '-v' in sys.argv else 0
        elif rs: bad += 1; print('DIFF', sec, line, rs[0]); print(src)
    print(f'clean snippets that misbehave: {bad}; error snippets that really go wrong when run anyway: {real}/{err}; '
          f'not run, the interpreter lacks something: {skipped.count(False)} clean, {skipped.count(True)} with an error')
    return bad
if __name__ == '__main__': sys.exit(bool(main()))
