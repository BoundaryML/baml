import { mkdirSync, readdirSync, readFileSync } from 'node:fs';
import { join, relative, sep } from 'node:path';
import { createHighlighter, type ThemedToken } from 'shiki';
import { describe, expect, it } from 'vitest';
import bamlGrammar from '../baml.tmLanguage.json';

const THEME = 'github-dark';

type ScopeExplanation = {
  content: string;
  scopes?: { scopeName: string }[];
};

const highlighter = await createHighlighter({
  langs: [bamlGrammar as never],
  themes: [THEME],
});

const fixturesDir = join(import.meta.dirname, 'fixtures');
const snapshotsDir = join(import.meta.dirname, 'snapshots');

function fixturePaths(dir = fixturesDir): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);

    if (entry.isDirectory()) {
      return fixturePaths(path);
    }

    return entry.isFile() && entry.name.endsWith('.baml') ? [path] : [];
  });
}

function fixtureName(path: string) {
  return relative(fixturesDir, path).split(sep).join('/');
}

function explanationParts(token: ThemedToken): ScopeExplanation[] {
  return (
    (token.explanation as ScopeExplanation[] | undefined) ?? [
      { content: token.content, scopes: [] },
    ]
  );
}

function formatScopeSnapshot(source: string) {
  const { tokens } = highlighter.codeToTokens(source, {
    includeExplanation: 'scopeName',
    lang: 'baml',
    theme: THEME,
  });

  const rows: string[] = [];

  tokens.forEach((line, lineIndex) => {
    let column = 0;

    for (const token of line) {
      for (const part of explanationParts(token)) {
        const start = column;
        const end = start + part.content.length;
        column = end;

        if (/^\s*$/.test(part.content)) {
          continue;
        }

        const range = `${lineIndex + 1}:${start + 1}-${end + 1}`;
        const text = JSON.stringify(part.content).padEnd(18);
        const scopes = (part.scopes ?? []).map((scope) => scope.scopeName);

        rows.push(`${range.padEnd(12)} ${text} ${scopes.join(' ')}`);
      }
    }
  });

  return `${rows.join('\n')}\n`;
}

describe('BAML TextMate grammar', () => {
  mkdirSync(snapshotsDir, { recursive: true });
  const fixtures = fixturePaths().sort();

  it('highlights map keys as expressions without changing constructor fields', () => {
    const leafScope = (source: string, content: string) => {
      const { tokens } = highlighter.codeToTokens(source, {
        includeExplanation: 'scopeName',
        lang: 'baml',
        theme: THEME,
      });
      const part = tokens
        .flat()
        .flatMap(explanationParts)
        .find((part) => part.content === content);
      expect(part, `missing token ${content}`).toBeDefined();
      return part?.scopes?.at(-1)?.scopeName;
    };
    expect(leafScope('global values = { key: 1 };', 'key')).toBe(
      'variable.other.readwrite.baml',
    );
    expect(leafScope('global values = { KeyKind.Foo: 1 };', 'KeyKind')).toBe(
      leafScope('global value = KeyKind.Foo;', 'KeyKind'),
    );
    expect(leafScope('global value = Point { key: 1 };', 'key')).toBe(
      'variable.other.property.baml',
    );
  });

  it('highlights tuple types, patterns, and slot access', () => {
    const leafScopes = (source: string) => {
      const { tokens } = highlighter.codeToTokens(source, {
        includeExplanation: 'scopeName',
        lang: 'baml',
        theme: THEME,
      });
      return tokens
        .flat()
        .flatMap(explanationParts)
        .filter((part) => part.content.trim() !== '')
        .map((part) => [
          part.content.trim(),
          part.scopes?.at(-1)?.scopeName.replace(/\.baml$/, ''),
        ]);
    };
    const inFunction = (body: string) =>
      leafScopes(`function F() -> int {\n${body}\n}`).slice(7, -1);

    const PROPERTY = 'variable.other.property';
    const ACCESSOR = 'punctuation.accessor';
    expect(inFunction('t.0')).toEqual([
      ['t', 'variable.other.readwrite'],
      ['.', ACCESSOR],
      ['0', PROPERTY],
    ]);
    // The lexer reads `0.1` as one float; it is still two slots.
    expect(inFunction('t?.0.1')).toEqual([
      ['t', 'variable.other.readwrite'],
      ['?.', ACCESSOR],
      ['0', PROPERTY],
      ['.', ACCESSOR],
      ['1', PROPERTY],
    ]);
    expect(inFunction('xs[0].1 + 1.5')).toContainEqual(['1', PROPERTY]);
    expect(inFunction('xs[0].1 + 1.5')).toContainEqual([
      '1.5',
      'constant.numeric.float',
    ]);
    expect(inFunction('[1..2]')).not.toContainEqual(['2', PROPERTY]);

    expect(inFunction('own (a, (b, _)) = p;')).toEqual(
      expect.arrayContaining([
        ['own', 'keyword.declaration.binding'],
        ['a', 'variable.other.binding'],
        ['b', 'variable.other.binding'],
        ['_', 'variable.language.wildcard'],
      ]),
    );
    expect(inFunction('if own (0, s) = p { s }')).toEqual(
      expect.arrayContaining([
        ['own', 'keyword.declaration.binding'],
        ['0', 'constant.numeric.integer'],
        ['s', 'variable.other.binding'],
      ]),
    );

    // A nested tuple type keeps the optional suffix inside the parameter.
    expect(
      leafScopes('function F(t: (int, (string, bool))?) -> (int,) { t }'),
    ).toEqual(
      expect.arrayContaining([
        ['?', 'keyword.operator.optional'],
        [')', 'punctuation.definition.parameters.end'],
      ]),
    );

    // `(cond) =>` in a guard is the arm arrow, not a lambda (parser's
    // MATCH_GUARD restriction), so the rest of the file stays in sync.
    const guarded = leafScopes(
      'function F() -> int {\n  match (b) {\n    Box { v: own n } if (ok(b)) => n,\n    _ => 1,\n  }\n}\nfunction G() -> int { 1 }',
    );
    expect(guarded).toContainEqual(['ok', 'entity.name.function']);
    expect(guarded).toContainEqual(['=>', 'keyword.operator.arrow']);
    expect(guarded).toContainEqual(['G', 'entity.name.function']);
    expect(guarded).not.toContainEqual(['ok', 'variable.parameter']);

    const scrutinee = inFunction('match ((a, b): (int, string)) { _ => 1 }');
    expect(scrutinee).toContainEqual(['int', 'support.type.primitive']);
    expect(scrutinee).toContainEqual(['string', 'support.type.primitive']);

    expect(inFunction('match t?.1.0 { _ => 0 }')).toEqual(
      expect.arrayContaining([
        ['1', PROPERTY],
        ['0', PROPERTY],
      ]),
    );

    // Tuple types inside a call's type arguments.
    const typeArgs = inFunction('reflect.Type.of<(never, string)>()');
    expect(typeArgs).toContainEqual([
      '<',
      'punctuation.definition.type-arguments.begin',
    ]);
    expect(typeArgs).toContainEqual(['never', 'support.type.primitive']);
    expect(typeArgs).toContainEqual(['string', 'support.type.primitive']);
    expect(typeArgs).toContainEqual(['of', 'entity.name.function']);

    // A parenthesized function or suffixed type in a pattern is a type, not a
    // tuple destructure.
    const tupleScope = (source: string) => {
      const { tokens } = highlighter.codeToTokens(source, {
        includeExplanation: 'scopeName',
        lang: 'baml',
        theme: THEME,
      });
      return tokens
        .flat()
        .flatMap(explanationParts)
        .some((part) =>
          part.scopes?.some((s) => s.scopeName.includes('destructure.tuple')),
        );
    };
    expect(
      tupleScope('function F() -> int {\n  own f: (int) -> int = g;\n}'),
    ).toBe(false);
    expect(
      tupleScope(
        'function F() -> int {\n  match (x) {\n    (int) -> int => 1,\n    (int | string)[] => 2,\n    (int | string)? => 3,\n  }\n}',
      ),
    ).toBe(false);
    expect(tupleScope('function F() -> int {\n  own (a, b) = p;\n}')).toBe(
      true,
    );
    // `as` inside a literal is not a `(T as I).Assoc` projection.
    const literalAs = inFunction('match v { ("as", own item) => item }');
    expect(literalAs).toContainEqual(['item', 'variable.other.binding']);
    expect(inFunction('match v { (T as I).Assoc => 1 }')).toContainEqual([
      'Assoc',
      'entity.name.type.associated',
    ]);
  });

  it('reads `own`, `global` and `type` as keywords only where they bind', () => {
    const KEYWORD = /^keyword\.declaration\./;
    const keywords = (source: string) => {
      const { tokens } = highlighter.codeToTokens(source, {
        includeExplanation: 'scopeName',
        lang: 'baml',
        theme: THEME,
      });
      return tokens
        .flat()
        .flatMap(explanationParts)
        .filter((part) => KEYWORD.test(part.scopes?.at(-1)?.scopeName ?? ''))
        .map((part) => part.content.trim());
    };
    const inBody = (body: string) =>
      keywords(`function F() -> int {\n  ${body}\n}`).slice(1);
    const inMatch = (arm: string) => inBody(`match (c) {\n    ${arm}\n  }`);

    for (const body of [
      'own x = 1;',
      'own x: map<string, int> = m;',
      'own as = 1;',
      'own (a, (b, _)) = p;',
      'own (\n    a,\n    b,\n  ) = p;',
      'own [a, ..rest]: string[] = xs else { return 0 };',
      'own [] : int[] = xs;',
      'own n.C<int> { a, b: (x, y) } = c;',
      'for (own x in xs) { }',
      'for (own (a, b) in xs) { }',
      'for (own i = 0; i < 3; i += 1) { }',
      'if own x: int = c { x }',
      'while own [a] = c { }',
      'c is own x',
    ]) {
      expect(inBody(body), body).toEqual(['own']);
    }
    for (const body of ['type T = t;', 'type U extends I & J = t;']) {
      expect(inBody(body), body).toEqual(['type']);
    }
    for (const arm of [
      'own x => 1,',
      'own (a, 1) | (1, a) => a,',
      'own C { a } | D { a } => a,',
      'C { a: own x } => x,',
    ]) {
      expect(inMatch(arm), arm).toEqual(['own']);
    }
    expect(keywords('global x: int = 1;')).toEqual(['global']);
    expect(keywords('type A = int\nglobal x = 1;')).toEqual(['type', 'global']);

    for (const body of [
      'own + own * own',
      'own.x + own.m() + own?.y',
      'own(1); own(1, 2) == own[0]',
      'own = 2; own += 1; own',
      'own == 1',
      'own is int',
      'own as B',
      'own-price = 1',
      'if (own == 1) { own } else { -own }',
      'type = 2; type + type.x; type(1)',
      'type is int',
      'global = 2; global + global.x + global(1)',
      'const = 2; const + 1',
      'let + 1',
    ]) {
      expect(inBody(body), body).toEqual([]);
    }
    for (const arm of ['own => 1,', 'own[] => 2,', 'own.X => 3,']) {
      expect(inMatch(arm), arm).toEqual([]);
    }
  });

  it('reads the ownership words only where they say something', () => {
    const WORD =
      /^(?:keyword\.declaration\.binding|storage\.modifier\.ownership|keyword\..*\.(?:drop|lend|lends|binding-lifetime))\.baml$/;
    const words = (source: string) => {
      const { tokens } = highlighter.codeToTokens(source, {
        includeExplanation: 'scopeName',
        lang: 'baml',
        theme: THEME,
      });
      return tokens
        .flat()
        .flatMap(explanationParts)
        .filter((part) => WORD.test(part.scopes?.at(-1)?.scopeName ?? ''))
        .map((part) => part.content.trim());
    };
    const inBody = (body: string) =>
      words(`function F() -> int {\n  ${body}\n}`);

    for (const [body, expected] of [
      ['borrow x = 1;', ['borrow']],
      ['borrow mut x: int = 1;', ['borrow mut']],
      ['borrow mut = c;', ['borrow']],
      ['borrow mut mut = c;', ['borrow mut']],
      ['borrow as = c;', ['borrow']],
      [
        'borrow [mut a, .., mut b] = xs else { return 0 };',
        ['borrow', 'mut', 'mut'],
      ],
      ['borrow n.C<int> { a, mut b, c: mut d } = c;', ['borrow', 'mut', 'mut']],
      ['borrow (a, (mut b, _: int)) = p;', ['borrow', 'mut']],
      ['if (borrow [mut a] = c.xs) { a } else { 0 }', ['borrow', 'mut']],
      ['if borrow mut a = c.xs { a }', ['borrow mut']],
      ['while (own x: Item = xs.pop()) { }', ['own']],
      ['for (borrow mut item in xs) { }', ['borrow mut']],
      ['match (c) { borrow mut d: D => 1 }', ['borrow mut']],
      ['match (c) { borrow C { a } | D { a } => a }', ['borrow']],
      ['f(mut a, own b.c, name = own d);', ['mut', 'own', 'own']],
      ['[own a, mut b.c, d]', ['own', 'mut']],
      ['C { a: own b, c: mut d.e }', ['own', 'mut']],
      ['f({ "a": own b, "c": mut d.e })', ['own', 'mut']],
      ['drop x;', ['drop']],
      ['lend x.y', ['lend']],
      ['match (c) { _ => lend x }', ['lend']],
      ['(binding_lifetime cart).level', ['binding_lifetime']],
      [
        'f((mut x, own y: int) -> int |mut a, own b.c| { x })',
        ['mut', 'own', 'mut', 'own'],
      ],
      ['f((x) -> |mut a| { x }, own b)', ['mut', 'own']],
      [
        'f((c) -> C lends { c } throws E |own d| { c }, own e)',
        ['lends', 'own', 'own'],
      ],
      ['f((c) -> lends { c } { c })', ['lends']],
      ['spawn |own a| { a }', ['own']],
      ['spawn "sum" with limit(3) |mut a, own b| { a }', ['mut', 'own']],
    ] as const) {
      expect(inBody(body), body).toEqual(expected);
    }
    for (const [source, expected] of [
      ['class C { mut a: int, b: int }', ['mut']],
      ['interface I {\n  mut a: int\n}', ['mut']],
      [
        'class C {\n  function f(last self, own a: A) -> int { 1 }\n}',
        ['last', 'own'],
      ],
      [
        'function f(mut a: C) -> C lends mut { mut a.b, a.c } { a }',
        ['mut', 'lends', 'mut', 'mut'],
      ],
      [
        'interface I {\n  function f(self) -> C lends { self } throws E\n  mut a: int\n}',
        ['lends', 'mut'],
      ],
      [
        'type T = (mut a?: A, own B) -> C lends { a } throws E',
        ['mut', 'own', 'lends'],
      ],
      [
        'type T = (mut ((int) -> void), own (mut (int) -> void)) -> once () -> int',
        ['mut', 'own', 'mut', 'once'],
      ],
    ] as const) {
      expect(words(source), source).toEqual(expected);
    }

    for (const body of [
      'borrow + borrow * borrow.x + borrow(1)',
      'borrow = 2; borrow[0] == borrow',
      'borrow as B',
      'mut + mut.x + mut(1); f(mut, own, mut = 1)',
      'once(1); last(self); a.last',
      'drop(x); drop = drop + 1; file.drop()',
      'lend[0]; lend(1) + lend; lend as B',
      'binding_lifetime(x).level',
      'match (c) { borrow => 1, borrow[] => 2, mut => 3, mut[] => 4 }',
      'C { own, mut: mut, lends: lends }',
      'a | mut',
      'if c is lends { 1 }',
    ]) {
      expect(inBody(body), body).toEqual([]);
    }
    for (const source of [
      'function f(mut: int, own: int, last: int) -> lends { lends }',
      'class C { mut: int, own: int, last: once, lends: int, drop: int }',
      'type T = (mut: int, own?: int) -> void',
      'type T = mut | own | once | lends',
    ]) {
      expect(words(source), source).toEqual([]);
    }
  });

  it('scopes the words under one `own` as names and the types as types', () => {
    const scopeOf = (body: string, content: string) => {
      const { tokens } = highlighter.codeToTokens(
        `function F() -> int {\n  ${body}\n}`,
        { includeExplanation: 'scopeName', lang: 'baml', theme: THEME },
      );
      return tokens
        .flat()
        .flatMap(explanationParts)
        .find((part) => part.content.trim() === content)
        ?.scopes?.at(-1)?.scopeName;
    };
    const NAME = 'variable.other.binding.baml';
    const TYPE = 'entity.name.type.baml';
    const body =
      'own (first, [second, ..third], fourth: T, _: U, Color.Red) = p;';
    for (const name of ['first', 'second', 'third', 'fourth']) {
      expect(scopeOf(body, name), name).toBe(NAME);
    }
    for (const type of ['T', 'U', 'Red']) {
      expect(scopeOf(body, type), type).toBe(TYPE);
    }
    // The comma of a type's arguments does not end the type.
    expect(scopeOf('own (a: Pair<T, U>, b) = p;', 'U')).toBe(TYPE);
    expect(scopeOf('own (a: Pair<T, U>, b) = p;', 'b')).toBe(NAME);
    // Without `own`, a bare word is a type to check.
    expect(scopeOf('match (c) { (own a, Circle) => a }', 'Circle')).toBe(TYPE);
    expect(
      scopeOf('match (c) { own (1, a) | (second, 1) => a }', 'second'),
    ).toBe(NAME);
  });

  it('reads `upcast` as the interface view only in `.upcast<T>()`', () => {
    const scopeStacks = (source: string) => {
      const { tokens } = highlighter.codeToTokens(source, {
        includeExplanation: 'scopeName',
        lang: 'baml',
        theme: THEME,
      });
      return tokens
        .flat()
        .flatMap(explanationParts)
        .filter((part) => part.content.trim() !== '')
        .map((part) => [
          part.content.trim(),
          (part.scopes ?? []).map((scope) => scope.scopeName).join(' '),
        ]);
    };
    const UPCAST = 'meta.expression.upcast.baml';
    const KEYWORD = 'keyword.operator.expression.upcast.baml';

    // Where `upcast` is a member, the scopes are those of any other member
    // name. A `<` that does not open type arguments followed by `(` must not
    // open the upcast context: it would swallow the code after it as types.
    const plain = 'upcasx';
    for (const body of [
      'own small = x.upcast < limit;\n  own next = small && true;\n  next',
      'if (x.upcast < limit) { 1 } else { 2 }',
      'f(x.upcast < a, b > c)',
      'own total = x.upcast + x.upcast() + x.upcast(1) + x?.upcast;\n  total',
      'self.upcast < other.upcast',
    ]) {
      const source = (name: string) =>
        `function F(x: T, limit: int) -> int {\n  ${body.replaceAll('upcast', name)}\n}\nfunction G() -> int {\n  1\n}`;
      const expected = scopeStacks(source(plain));
      const found = scopeStacks(source('upcast')).map(([text, stack]) => [
        text === 'upcast' ? plain : text,
        stack,
      ]);
      expect(found, body).toEqual(expected);
      expect(JSON.stringify(found), body).not.toContain(UPCAST);
    }

    // The view: `upcast` is the keyword, the type arguments and the empty
    // parentheses belong to it, and what follows is scoped as after a call.
    for (const receiver of ['x', 'self', 'a.b', 'make()', 'xs[0]']) {
      const view = scopeStacks(
        `function F() -> string {\n  own name = ${receiver}.upcast<Boxed<int>>().name;\n  name\n}\nfunction G() -> int {\n  1\n}`,
      );
      const at = view.findIndex(([text]) => text === 'upcast');
      expect(view[at][1], receiver).toContain(KEYWORD);
      const inside = view.filter(([, stack]) => stack.includes(UPCAST));
      expect(
        inside.map(([text]) => text),
        receiver,
      ).toEqual(['.', 'upcast', '<', 'Boxed', '<', 'int', '>', '>', '(', ')']);
      const after = view.slice(at).map(([text]) => text);
      expect(after.slice(9, 12), receiver).toEqual(['.', 'name', ';']);
      expect(
        view.find(([text]) => text === 'G'),
        receiver,
      ).toEqual(['G', expect.stringContaining('entity.name.function')]);
    }
  });

  it('separates comma-separated fields on one line', () => {
    const scopes = (source: string) => {
      const { tokens } = highlighter.codeToTokens(source, {
        includeExplanation: 'scopeName',
        lang: 'baml',
        theme: THEME,
      });
      return tokens
        .flat()
        .flatMap(explanationParts)
        .filter((part) => part.content.trim() !== '')
        .map((part) => [
          part.content.trim(),
          part.scopes?.at(-1)?.scopeName.replace(/\.baml$/, ''),
        ]);
    };
    const PROPERTY = 'variable.other.property';

    const inline = scopes(
      'class X { first: map<map<string, int>, (int, bool)>, second: string @alias("a, b"), third: int }',
    );
    for (const name of ['first', 'second', 'third']) {
      expect(inline).toContainEqual([name, PROPERTY]);
    }
    // Commas inside type arguments, tuple types, and attribute arguments do
    // not end the field.
    for (const name of ['map', 'int', 'bool', 'string']) {
      expect(inline).not.toContainEqual([name, PROPERTY]);
    }
    expect(inline).toContainEqual([',', 'punctuation.separator.comma']);

    const multiline = scopes(
      'class Y {\n  a: map<map<string, int>, int>\n  b: string\n}',
    );
    expect(multiline).toContainEqual(['a', PROPERTY]);
    expect(multiline).toContainEqual(['b', PROPERTY]);
  });

  it('uses one recursive brace context for map and block expressions', () => {
    const openingScopes = (body: string) => {
      const { tokens } = highlighter.codeToTokens(`global value = ${body};`, {
        includeExplanation: 'scopeName',
        lang: 'baml',
        theme: THEME,
      });
      return tokens
        .flat()
        .flatMap(explanationParts)
        .find((part) => part.content === '{')
        ?.scopes?.map((scope) => scope.scopeName);
    };
    for (const key of [
      'key + 1',
      'f()',
      '-key',
      'keys[0]',
      '(key + 1)',
      'f(g(h(key)))',
      'Point { x: 1, y: 2 }',
      'if (flag) { 1 } else { 2 }',
      'f("a:b}")',
      'f(`a:b}`)',
      'f(``a:b}``)',
      'f(/* : } */ key)',
      'f<int, string>()',
    ]) {
      expect(openingScopes(`{ ${key}: 1 }`), key).toContain(
        'meta.expression.braced.baml',
      );
    }
    for (const body of [
      '{ key + 1 }',
      '{ f("a:b}") }',
      '{ f(`a:b}`) }',
      '{ f(``a:b}``) }',
      '{ ``a:b}`` }',
      '{ f(/* : } */ key) }',
      '{ key // not a map: value',
      '{ own x: int = 1; x }',
      '{ /* comment */ own x: int = 1; x }',
      '{ (x: int) -> int { x } }',
      '{ Point { x: 1, y: 2 } }',
    ]) {
      expect(openingScopes(body), body).toContain(
        'meta.expression.braced.baml',
      );
    }
    expect(openingScopes('map { key + 1: f() }')).toContain(
      'meta.expression.map.baml',
    );
  });

  it('reuses expression rules for multiline nested map keys and values', () => {
    const { tokens } = highlighter.codeToTokens(
      `global value = {
    f(
        [KeyKind.Foo],
        { "nested": g() }
    ): {
        key: h(),
    },
};`,
      {
        includeExplanation: 'scopeName',
        lang: 'baml',
        theme: THEME,
      },
    );
    const parts = tokens.flat().flatMap(explanationParts);
    const key = parts.find((part) => part.content === 'key');
    expect(key?.scopes?.at(-1)?.scopeName).toBe(
      'variable.other.readwrite.baml',
    );
    expect(
      key?.scopes?.filter(
        (scope) => scope.scopeName === 'meta.expression.braced.baml',
      ).length,
    ).toBe(2);
    for (const name of ['f', 'g', 'h']) {
      const call = parts.find((part) => part.content === name);
      expect(call?.scopes?.map((scope) => scope.scopeName)).toContain(
        'entity.name.function.baml',
      );
    }
  });

  for (const fixture of fixtures) {
    const name = fixtureName(fixture);

    it(`tokenizes ${name}`, async () => {
      const source = readFileSync(fixture, 'utf8');

      await expect(formatScopeSnapshot(source)).toMatchFileSnapshot(
        join(snapshotsDir, `${name}.scope.txt`),
      );
    });
  }
});
