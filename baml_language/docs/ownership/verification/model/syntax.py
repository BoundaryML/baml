"""Parser for the BAML subset used in ownership.md."""
import re
from dataclasses import dataclass, field

TOK = re.compile(r'''(?P<ws>\s+|//[^\n]*)|(?P<num>\d+)|(?P<str>"[^"]*")|(?P<id>[A-Za-z_]\w*)
|(?P<op>\|\||&&|->|=>|==|!=|<=|>=|\+=|-=|\.\.\.|\.\.|[-+*/%<>=!(){}\[\],.:;|?&])''', re.X)


class N:
    """AST node: kind, line, attributes."""
    def __init__(self, k, line, **kw):
        self.k, self.line = k, line
        self.__dict__.update(kw)

    def __repr__(self):
        return f"{self.k}@{self.line}"


@dataclass
class Fn:
    name: str
    params: list            # (mode, name, type)   mode: look | mut | own
    ret: tuple
    ret_mut: bool
    loans: list             # None or [(mut, name, fields)]
    body: object
    line: int
    static: bool = True
    cls: str = None
    drops: bool = False     # the `drop` of `implements baml.Drop`
    bounds: dict = field(default_factory=dict)      # type parameter -> interface


@dataclass
class Cls:
    name: str
    tparams: list
    fields: dict            # name -> (mut, type)
    methods: dict = field(default_factory=dict)
    clone: bool = False     # `implements Clone`: the body is filled in unless it is written out


class ParseError(Exception):
    pass


class P:
    def __init__(self, src):
        self.t, i, line = [], 0, 1
        while i < len(src):
            m = TOK.match(src, i)
            if not m:
                raise ParseError(f"line {line}: bad char {src[i]!r}")
            if m.lastgroup != 'ws':
                self.t.append((m.lastgroup, m.group(), line))
            line += m.group().count('\n')
            i = m.end()
        self.t.append(('eof', '', line))
        self.i = 0

    def p(self, o=0): return self.t[min(self.i + o, len(self.t) - 1)][1]
    def kind(self, o=0): return self.t[min(self.i + o, len(self.t) - 1)][0]
    @property
    def line(self): return self.t[self.i][2]

    def adv(self):
        v = self.t[self.i][1]
        self.i += 1
        return v

    def acc(self, s):
        if self.p() == s and self.kind() != 'str':
            self.i += 1
            return True
        return False

    def exp(self, s):
        if not self.acc(s):
            raise ParseError(f"line {self.line}: expected {s!r}, got {self.p()!r}")

    # ---- types
    def type(self):
        t = self.type1()
        while self.p() == '|' and self.kind(1) == 'id':
            self.adv(); t = ('union', t, self.type1())
        return t

    def type1(self):
        if self.p() in ('mut', 'once') and self.p(1) == '(':
            k = self.adv(); f = self.type1(); return ('fn', k) + f[2:]
        if self.acc('('):
            ts = []
            while not self.acc(')'):
                ts.append(self.type()); self.acc(',')
            if self.acc('->'):
                return ('fn', 'look', tuple(ts), self.type())
            t = ts[0] if len(ts) == 1 else ('tuple',) + tuple(ts)
        else:
            n = self.adv(); args = []
            if n == 'baml' and self.acc('.'): n = self.adv()
            if self.acc('<'):
                while not self.acc('>'):
                    args.append(self.type()); self.acc(',')
            if n in ANY: t = ('Any', ANY[n])
            else: t = ('arr', args[1]) if n == 'map' else ('Handle' if n == 'Mutex' else n,) + tuple(args)
        while True:
            if self.p() == '[' and self.p(1) == ']':
                self.adv(); self.adv(); t = ('arr', t)
            elif self.acc('?'): pass                # `T?` follows the rules of `T`; reading a null field just stops the program
            else:
                return t

    def bound(self):
        n = self.adv()
        return self.adv() if self.acc('.') else n       # `baml.Clone`

    # ---- items
    def program(self):
        cls, fns, main = {}, {}, []
        while self.kind() != 'eof':
            if self.p() == 'class':
                c = self.klass(); cls[c.name] = c
            elif self.p() == 'function':
                f = self.fn(None); fns[f.name] = f
            else:
                main.append(self.stmt())
        return cls, fns, main

    def klass(self):
        self.exp('class'); name = self.adv(); tps = []
        if self.acc('<'):
            while not self.acc('>'):
                tps.append(self.adv()); self.acc(',')
        self.exp('{'); c = Cls(name, tps, {})
        while not self.acc('}'):
            if self.p() == 'function':
                f = self.fn(name); c.methods[f.name] = f
            elif self.acc('implements'):            # `implements baml.Drop { function drop(last self) ... }`
                i = self.adv()
                while self.acc('.'): i = self.adv()
                c.clone |= i == 'Clone'; self.exp('{')
                while not self.acc('}'): f = self.fn(name); f.drops = f.name == 'drop'; c.methods[f.name] = f
            else:
                m = self.acc('mut'); n = self.adv(); self.exp(':')
                c.fields[n] = (m, self.type()); self.acc(',')
        return c

    def fn(self, cls):
        line = self.line
        self.exp('function'); name = self.adv()
        bounds = {}
        if self.acc('<'):
            while not self.acc('>'):
                t = self.adv(); bounds[t] = self.bound() if self.acc('extends') else ''; self.acc(',')
        self.exp('('); ps, static = [], True
        while not self.acc(')'):
            mode = 'last' if self.p(1) == 'self' and self.acc('last') else 'own' if self.acc('own') else 'mut' if self.acc('mut') else 'look'
            n = self.adv()
            if n == 'self':
                static = False; ps.append((mode, n, (cls,)))
            else:
                self.exp(':'); ps.append((mode, n, self.type()))
            self.acc(',')
        ret, rmut = ('void',), False
        if self.acc('->'): ret = self.type()
        loans = None
        if self.acc('lends'):                       # `lends mut { ... }`: the caller may change the result
            rmut = self.acc('mut'); self.exp('{'); loans = []
            while not self.acc('}'):
                m = self.acc('mut'); r = self.adv(); fs = []
                while self.acc('.'):
                    fs.append(self.adv())
                loans.append((m, r, tuple(fs))); self.acc(',')
        if self.acc('throws'): self.type()
        return Fn(name, ps, ret, rmut, loans, self.block(), line, static, cls, bounds=bounds)

    def block(self):
        line = self.line
        self.exp('{'); ss = []
        while self.p() != '}':
            ss.append(self.stmt())
        end = self.line
        self.exp('}')
        return N('block', line, ss=ss, end=end)

    # ---- statements. a trailing expression without ';' has tail=True
    def pat(self):
        """returns (kind, ...)"""
        if self.acc('('):
            ns = []
            while not self.acc(')'):
                ns.append(self.adv()); self.acc(',')
            return ('tuple', ns)
        if self.acc('['):                           # [a, mut b, ..rest, z]
            ns, rest, pre = [], None, None
            while not self.acc(']'):
                if self.acc('..'): pre = len(ns); rest = self.adv() if self.kind() == 'id' else ''
                else: m = self.acc('mut'); ns.append((m, self.adv()))
                self.acc(',')
            return ('arr', len(ns) if pre is None else pre, ns, rest)
        n = self.adv()
        if self.acc('<'):                           # Zip<int, int> { a, b }
            while not self.acc('>'): self.type(); self.acc(',')
        if self.acc('{'):
            fs = []
            while not self.acc('}'):
                m = self.acc('mut'); fs.append((m, self.adv())); self.acc(',')
            return ('cls', n, fs)
        return ('var', n)

    def stmt(self):
        line, t = self.line, self.p()
        if t == 'own' and (self.p(1) == '[' or self.kind(1) == 'id' and self.p(2) == '{'):       # own C { a, b } = e
            self.adv(); pt = self.pat(); self.exp('='); e = self.expr(); self.acc(';')
            return N('ownpat', line, pat=pt, e=e)
        if t in ('break', 'continue'):
            self.adv(); self.acc(';'); return N(t, line)
        if t == 'return':
            self.adv(); e = None if self.p() in (';', '}') else self.expr(); self.acc(';')
            return N('return', line, e=e)
        if t == 'match': return self.match()
        if t == 'own' and self.kind(1) == 'id':
            self.adv(); n = self.adv(); ty = None
            if self.acc(':'): ty = self.type()
            self.exp('='); e = self.expr(); self.acc(';')
            return N('own', line, x=n, ty=ty, e=e)
        if t == 'global':
            self.adv(); n = self.adv(); self.exp('='); e = self.expr(); self.acc(';')
            return N('global', line, x=n, e=e)
        if t == 'borrow':
            self.adv(); m = self.acc('mut'); pt = self.pat()
            self.exp('='); e = self.expr(); self.acc(';')
            return N('borrow', line, m=m, pat=pt, e=e)
        if t == 'drop':
            self.adv(); n = self.adv(); self.acc(';')
            return N('drop', line, x=n)
        if t == 'defer' and self.p(1) == '{':
            self.adv(); return N('defer', line, b=self.block())
        if t == 'lend':
            self.adv(); e = self.expr(); self.acc(';')
            return N('loan', line, e=e)
        if t == 'if':
            self.adv(); self.exp('(')
            if self.p() in ('own', 'borrow'):           # if (borrow c: Circle = shape) { ... } is a two-armed match
                pt = self.arm(); self.exp('='); e = self.expr(); self.exp(')'); a = self.block()
                b = self.block() if self.acc('else') else N('block', self.line, ss=[], end=self.line)
                return N('match', line, e=e, arms=[(pt, a), (('any',), b)])
            c = self.expr(); self.exp(')')
            a = self.block(); b = None
            if self.acc('else'):
                b = self.block() if self.p() != 'if' else N('block', self.line, ss=[self.stmt()], end=line)
            return N('if', line, c=c, a=a, b=b)
        if t == 'while':
            self.adv(); self.exp('('); c = self.expr(); self.exp(')')
            return N('while', line, c=c, b=self.block())
        if t == 'for':
            self.adv(); self.exp('('); mode = self.adv()
            if mode == 'borrow' and self.acc('mut'): mode = 'mut'
            pt = self.pat()
            if self.acc('='):                           # for (borrow x = a; cond; borrow x = x.next)
                e = self.expr(); self.exp(';'); c = self.expr(); self.exp(';'); self.exp('borrow'); m = 'mut' if self.acc('mut') else 'borrow'
                if self.adv() != pt[1] or m != mode: raise ParseError(f'line {line}: the last part borrows `{pt[1]}` again')
                self.exp('='); n = self.expr(); self.exp(')')
                return N('walk', line, x=pt[1], m=mode == 'mut', e=e, c=c, n=n, b=self.block())
            self.exp('in'); e = self.expr(); self.exp(')')
            return N('for', line, mode=mode, pat=pt, e=e, b=self.block())
        if t == 'scope' and self.p(1) == '{':
            self.adv(); return N('scope', line, b=self.block())
        if t == '{':
            b = self.block()
            if self.acc('catch'): return N('try', line, b=b, c=self.block())
            return N('blockstmt', line, b=b)
        if t == 'throw':
            self.adv(); e = self.expr(); self.acc(';')
            return N('throw', line, e=e)
        e = self.expr()
        if self.p() in ('=', '+=', '-='):
            op = self.adv(); r = self.expr(); self.acc(';')
            return N('assign', line, op=op, l=e, r=r)
        semi = self.acc(';')
        return N('expr', line, e=e, tail=not semi)

    def arm(self):
        """null | _ | own x[: T] | borrow [mut] x[: T] | own/borrow T { fields }"""
        if self.acc('null'): return ('null',)
        if self.acc('_'): return ('any',)
        own = self.adv() == 'own'; m = not own and self.acc('mut')
        pt = self.pat()
        if pt[0] == 'cls': return ('own' if own else 'borrow', m, pt, (pt[1],))
        if pt[0] == 'arr': return ('own' if own else 'borrow', m, pt, None)
        return ('own' if own else 'borrow', m, pt, self.type() if self.acc(':') else None)

    def match(self):
        line = self.line
        self.exp('match'); self.exp('('); e = self.expr(); self.exp(')'); self.exp('{'); arms = []
        while not self.acc('}'):
            pt = self.arm(); self.exp('=>'); l = self.line
            b = self.block() if self.p() == '{' else N('block', l, ss=[self.stmt()], end=l)
            arms.append((pt, b)); self.acc(',')
        return N('match', line, e=e, arms=arms)

    # ---- expressions
    def expr(self, lvl=0):
        ops = [('&&', '||'), ('==', '!=', '<', '>', '<=', '>='), ('+', '-'), ('*', '/', '%')]
        if lvl == len(ops):
            return self.unary()
        l = self.expr(lvl + 1)
        while self.p() in ops[lvl] and self.kind() == 'op':
            line = self.line; o = self.adv(); l = N('bin', line, op=o, l=l, r=self.expr(lvl + 1))
        return l

    def marked(self):
        if self.acc('...'): return ('...', self.expr())
        m = 'own' if self.p() == 'own' and self.acc('own') else 'mut' if self.p() == 'mut' and self.acc('mut') else ''
        return (m, self.expr())

    def unary(self):
        if self.p() == 'binding_lifetime' and self.kind(1) == 'id':
            line = self.line; self.adv(); return N('perm', line, e=self.unary())
        if self.p() == 'await':
            line = self.line; self.adv(); return N('await', line, e=self.unary())
        e = self.atom()
        while True:
            line = self.line
            if self.acc('.'):
                n = self.adv()
                e = N('method', line, r=e, name=n, args=self.args()) if self.p() == '(' else N('field', line, e=e, f=n)
            elif self.p() == '[':
                self.adv(); i = self.expr(); self.exp(']'); e = N('index', line, e=e, i=i)
            elif self.p() == '(' and e.k == 'var':
                e = N('call', line, f=e.x, args=self.args())
            else:
                return e

    def args(self):
        self.exp('('); a = []
        while not self.acc(')'):
            a.append(self.marked()); self.acc(',')
        return a

    def caps(self):
        """|mut a.b, own c|  ->  [(mode, name, fields)]"""
        cs = []
        if self.acc('||'):
            return cs
        if self.acc('|'):
            while not self.acc('|'):
                m = self.adv(); n = self.adv(); fs = []
                while self.acc('.'): fs.append(self.adv())
                cs.append((m, n, tuple(fs))); self.acc(',')
        return cs

    def is_lambda(self):
        d, j = 0, self.i
        while True:
            v = self.t[j][1]
            d += (v == '(') - (v == ')')
            if self.t[j][0] == 'eof': return False
            j += 1
            if d == 0: return self.t[j][1] == '->'

    def atom(self):
        line, k, v = self.line, self.kind(), self.p()
        if k == 'num': return N('int', line, v=int(self.adv()))
        if k == 'str': return N('str', line, v=self.adv()[1:-1])
        if v == '(':
            if self.is_lambda():
                self.adv(); ps = []
                while not self.acc(')'):
                    n = self.adv(); ty = self.type() if self.acc(':') else None
                    ps.append((n, ty)); self.acc(',')
                self.exp('->'); cs = self.caps()
                return N('lambda', line, ps=ps, caps=cs, b=self.block())
            self.adv(); e = self.expr(); self.exp(')'); return e
        if v == '[':
            self.adv(); es = []
            while not self.acc(']'):
                es.append(self.marked()); self.acc(',')
            return N('array', line, es=es)
        if v == '{' and (self.p(1) == '...' or self.kind(1) == 'str' and self.p(2) == ':'):       # a map is a list whose places have names
            self.adv(); es, ks = [], []
            while not self.acc('}'):
                if self.p() == '...': ks.append(None)
                else: ks.append(self.adv()[1:-1]); self.exp(':')
                es.append(self.marked()); self.acc(',')
            return N('array', line, es=es, keys=ks)
        if v == '{':
            return self.block()
        if v in ('spawn', 'global_spawn'):
            self.adv(); d = v == 'global_spawn'; cs = self.caps()
            return N('spawn', line, detached=d, caps=cs, b=self.block())
        if k == 'id':
            self.adv()
            if v == 'null': return N('null', line)
            if v in ('true', 'false'): return N('int', line, v=int(v == 'true'))
            if v[0].isupper() and self.p() == '{':
                self.adv(); fs = []
                while not self.acc('}'):
                    if self.p() == '...': m, e = self.marked(); fs.append((m, m, e)); self.acc(','); continue
                    n = self.adv(); self.exp(':'); m, e = self.marked()
                    fs.append((n, m, e)); self.acc(',')
                return N('lit', line, c=v, fs=fs)
            return N('var', line, x=v)
        raise ParseError(f"line {line}: unexpected {v!r}")


def at(line, name, fields=()):
    """the expression `name.a.b`"""
    e = N('var', line, x=name)
    for f in fields: e = N('field', line, e=e, f=f)
    return e


def subst(t, m):
    """the type t, with its type parameters filled in"""
    if not t: return t
    if isinstance(t[0], tuple): return tuple(subst(x, m) for x in t)           # a closure's parameters
    if len(t) == 1 and t[0] in m: return m[t[0]]
    return (t[0],) + tuple(subst(x, m) if isinstance(x, tuple) else x for x in t[1:])


def pnames(pt):
    """the names a pattern declares"""
    if pt[0] == 'var': return {pt[1]}
    if pt[0] == 'tuple': return set(pt[1])
    return {n for _, n in pt[2]} | ({pt[3]} if pt[0] == 'arr' and pt[3] else set())


def scoped(x, bd):
    """[(part, the names declared around it)] of something that declares names, None for anything else"""
    if x.k == 'block':
        out, bd = [], set(bd)
        for s in x.ss:
            out.append((s, set(bd)))
            if s.k == 'own': bd.add(s.x)
            elif s.k in ('ownpat', 'borrow'): bd |= pnames(s.pat)
        return out
    if x.k == 'for': return [(x.e, bd), (x.b, bd | pnames(x.pat))]
    if x.k == 'walk': return [(x.e, bd), ([x.c, x.n, x.b], bd | {x.x})]
    if x.k == 'match': return [(x.e, bd)] + [(a, bd | pnames(pt[2]) if len(pt) > 2 else bd) for pt, a in x.arms]
    if x.k in ('lambda', 'spawn'): return [(x.b, bd | {n for n, _ in getattr(x, 'ps', [])})]


def free(b, bound):
    """what b uses from around it: [(name, fields up to the first index, line)]"""
    out = []
    def go(x, bd):
        if isinstance(x, (list, tuple)):
            for y in x: go(y, bd)
        if not isinstance(x, N) or x.k == 'perm': return
        if (parts := scoped(x, bd)) is not None:
            for y, b in parts: go(y, b)
            return
        r, fs = x, []
        while r.k in ('field', 'index'):
            if r.k == 'index': go(r.i, bd); fs = []
            else: fs.insert(0, r.f)
            r = r.e
        if r.k == 'var':
            if r.x not in bd: out.append((r.x, tuple(fs), x.line))
            return
        if r is not x: go(r, bd); return
        if x.k in ('call', 'drop') and (n := x.f if x.k == 'call' else x.x) not in bd: out.append((n, (), x.line))
        for a, y in x.__dict__.items():
            if a not in ('k', 'line'): go(y, bd)
    go(b, set(bound))
    return out


def templates(text):
    """statements written as `one;|two;|{ three }`, split where a `|` or a new line follows a whole one"""
    return re.split(r'(?<=[;}])[|\n]', text)


ANY = {'AnyFunction': 'any', 'SharedFunction': 'look', 'MutFunction': 'mut', 'OnceFunction': 'once'}


def parse(src):
    return P(src).program()
