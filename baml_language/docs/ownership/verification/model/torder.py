"""In what order each class's `drop` runs: python3 torder.py"""
import sys
from interp import Interp, Bad

T = 'implements baml.Drop { function drop(last self) -> void throws never { print(self.id); } } }\n'
PRE = ('class A { id: int\n ' + T + 'class Two { first: A\n second: A }\nclass Out { id: int\n first: A\n second: A\n ' + T
       + 'class Deep { mut one: Out\n two: A }\n')
BOOM = 'function boom(n: int) -> void { throw A { id: n }; }\n'
A = lambda n: 'A { id: %d }' % n
CASES = {
    'the object, then its fields': (f'own o = Out {{ id: 0, first: {A(1)}, second: {A(2)} }};\ndrop o;', [0, 1, 2]),
    'as declared, not as written': (f'own o = Out {{ second: {A(2)}, first: {A(1)}, id: 0 }};\ndrop o;', [0, 1, 2]),
    'no drop of its own': (f'own o = Two {{ second: {A(2)}, first: {A(1)} }};\ndrop o;', [1, 2]),
    'at the end of a block': (f'{{ own o = Two {{ second: {A(2)}, first: {A(1)} }}; print(o); }}\nown p = {A(3)};\ndrop p;', [1, 2, 3]),
    'inside each other': (f'own d = Deep {{ two: {A(4)}, one: Out {{ second: {A(3)}, id: 1, first: {A(2)} }} }};\ndrop d;', [1, 2, 3, 4]),
    'a field given a new value': (f'own d = Deep {{ two: {A(4)}, one: Out {{ id: 1, first: {A(2)}, second: {A(3)} }} }};\n'
                                  f'd.one = Out {{ id: 5, first: {A(6)}, second: {A(7)} }};\ndrop d;', [1, 2, 3, 5, 6, 7, 4]),
    'called as a method': (f'own o = Out {{ id: 0, first: {A(1)}, second: {A(2)} }};\no.drop();\nown p = {A(3)};\ndrop p;', [0, 1, 2, 3]),
    'called on one path': (f'own o = {A(1)};\nif (true) {{ o.drop(); }}\nown p = {A(2)};\ndrop p;', [1, 2]),
    'called on something new': (f'{A(1)}.drop();\nown p = {A(2)};\ndrop p;', [1, 2]),
    'the rest of a list, after a break': (f'own l = [{A(1)}, {A(2)}, {A(3)}];\nfor (own x in l) {{ break; }}\nown p = {A(4)};\ndrop p;', [1, 2, 3, 4]),
    'the rest of a list, after a return': (f'function f(own l: A[]) -> void {{ own q = {A(4)}; for (own x in l) {{ if (x.id > 1) {{ return; }} }} }}\nf([{A(1)}, {A(2)}, {A(3)}]);', [1, 2, 3, 4]),
    'the rest of a list, after a throw': (f'{{ own q = {A(4)}; for (own x in [{A(1)}, {A(2)}]) {{ throw "a"; }} }} catch {{ own p = {A(5)}; }}', [1, 2, 4, 5]),
    'a whole list, loop done': (f'for (own x in [{A(1)}, {A(2)}]) {{ }}\nown p = {A(3)};', [1, 2, 3]),
    'what a list pattern skips': (f'match ([{A(1)}, {A(2)}, {A(3)}]) {{ own [a, ..] => {{ drop a; }}, _ => {{ }} }}\nown p = {A(4)};', [2, 3, 1, 4]),
    'a value nobody kept': (f'[{A(1)}, {A(2)}];\nown p = {A(3)};', [1, 2, 3]),
    'a value nobody kept, then a throw': (f'function f(a: A) -> void {{ throw "a"; }}\n{{ own q = {A(2)}; f({A(1)}); }} catch {{ own p = {A(3)}; }}', [1, 2, 3]),
    'a defer that fails': (BOOM + f'{{ own q = {A(1)}; defer {{ boom(9); }} own r = {A(2)}; }} catch {{ own p = {A(3)}; }}', [2, 1, 3, 9]),
    'a defer that fails during an error': (BOOM + f'{{ own q = {A(1)}; defer {{ boom(9); }} own r = {A(2)}; throw {A(8)}; }} catch {{ own p = {A(3)}; }}', [2, 1, 3, 8, 9]),
    'a returned value, when cleanup fails': (BOOM + f'function f() -> A {{ own q = {A(1)}; defer {{ boom(9); }} return {A(2)}; }}\n{{ own r = f(); print(r); }} catch {{ own p = {A(3)}; }}', [1, 2, 3, 9]),
    'a returned value, when a task fails': (f'function f() -> A {{ own q = {A(1)}; scope {{ spawn {{ throw "t"; }}; return {A(2)}; }} }}\n{{ own r = f(); print(r); }} catch {{ own p = {A(3)}; }}', [2, 1, 3]),
    'under borrow': (f'borrow o = Two {{ second: {A(2)}, first: {A(1)} }};\ndrop o;', [1, 2]),
}


class Seen(Interp):
    def ev(self, e):
        if e.k == 'call' and e.f == 'print' and e.args[0][1].k == 'field': self.seen.append(self.val(e.args[0][1]))        # `print(self.id)`, inside a `drop`
        return super().ev(e)


if __name__ == '__main__':
    from checker import Checker
    wrong = 0
    for k, (src, want) in CASES.items():
        it = Seen(PRE, src, False, 4000); it.seen = []
        e = Checker(src, PRE).check({})
        try: it.run({}); it.finish()
        except Bad as b: e = [b]
        if e or it.seen != want: wrong += 1; print('WRONG', k, e[:2], it.seen, 'instead of', want)
    print(f'{len(CASES)} programs, {wrong} wrong'); sys.exit(bool(wrong))
