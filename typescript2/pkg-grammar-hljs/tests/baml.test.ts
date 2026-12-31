import { mkdirSync, readdirSync, readFileSync } from 'node:fs';
import { join, relative, sep } from 'node:path';
import hljs from 'highlight.js';
import { describe, expect, it } from 'vitest';
import baml from '../src/baml.js';

hljs.registerLanguage('baml', baml);

// The .baml fixtures are shared with the TextMate grammar package; this
// package registers the hljs definition and runs every fixture through it.
const fixturesDir = join(
  import.meta.dirname,
  '..',
  '..',
  'pkg-grammar',
  'tests',
  'fixtures',
);
const snapshotsDir = join(import.meta.dirname, 'snapshots');

// Fixtures that exercise the showcase-style BAML surface. These must
// score relevance > 0 so hljs auto-detection has a chance on real BAML.
const SHOWCASE_FIXTURES = new Set([
  'baml_tests__class_decls.baml',
  'baml_tests__enum_decls.baml',
]);

// The showcase__* fixtures are showcase-style by
// construction (real-world files: clients, prompts, tests).
const isShowcase = (name: string) =>
  SHOWCASE_FIXTURES.has(name) || name.startsWith('showcase__');

// Representative fixtures whose highlighted HTML is snapshotted.
const SNAPSHOT_FIXTURES = new Set([
  'showcase__golden_sample.baml', // declarations, prompts, match, lambdas, tests
  'showcase__sentiment__sentiment.baml', // client values and a prompt template
  'baml_tests__own_else_defer.baml', // statements: own/defer/for/while
  'ownership__shop.baml', // ownership words
]);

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

describe('BAML highlight.js language', () => {
  mkdirSync(snapshotsDir, { recursive: true });
  const fixtures = fixturePaths().sort();

  it('finds the shared fixtures', () => {
    expect(fixtures.length).toBeGreaterThan(0);
    for (const showcase of [...SHOWCASE_FIXTURES, ...SNAPSHOT_FIXTURES]) {
      expect(fixtures.map(fixtureName)).toContain(showcase);
    }
  });

  it('registers under the baml alias', () => {
    expect(hljs.getLanguage('baml')?.name).toBe('BAML');
  });

  it('treats $-joined identifiers as single tokens, not keyword fragments', () => {
    // Lexer Word forms: `Foo$bar` segments and the `$`-prefixed `$stream`.
    const code = [
      'function ExtractResume$render_prompt(x: string) -> string {',
      '  own for$each = $stream;',
      '  own is$match = if$else;',
      '  for$each',
      '}',
    ].join('\n');

    const { value, illegal } = hljs.highlight(code, { language: 'baml' });
    expect(illegal).toBe(false);

    // The declaration title spans the whole $-joined name.
    expect(value).toContain(
      '<span class="hljs-title function_">ExtractResume$render_prompt</span>',
    );

    // No keyword fragment may be carved out of a $-joined identifier: `for`,
    // `is`, `if`, `else` appear only inside `for$each` / `is$match` /
    // `if$else`, so the only keyword spans are the real ones.
    const keywordSpans = [
      ...value.matchAll(/<span class="hljs-keyword">([^<]*)<\/span>/g),
    ]
      .map((m) => m[1])
      .sort();
    expect(keywordSpans).toEqual(['function', 'own', 'own']);
  });

  // The words of `words` that `code` uses as keywords.
  const keywordsIn = (words: RegExp) => (code: string) =>
    [
      ...hljs
        .highlight(code, { language: 'baml' })
        .value.matchAll(/<span class="hljs-keyword">([^<]*)<\/span>/g),
    ]
      .map((m) => m[1])
      .filter((word) => words.test(word));

  it('reads `own`, `global` and `type` as keywords only where they bind', () => {
    const keywords = keywordsIn(/^(?:own|global|type|let|const)$/);

    for (const code of [
      'own x = 1;',
      'own\n  x = 1;',
      'own as = 1;',
      'own (a, (b, _)) = p;',
      'own (\n  a,\n  b,\n) = p;',
      'own [a, ..rest]: string[] = xs else { return 0 };',
      'own n.C<int> { a, b: (x, y) } = c;',
      'for (own (a, b) in xs) { }',
      'match (c) { own (a, 1) | (1, a) => a }',
      'match (c) { x: (own (a, b)) => a }',
      '`${own x = 1; x}`',
    ]) {
      expect(keywords(code), code).toEqual(['own']);
    }
    expect(keywords('global x: int = 1;')).toEqual(['global']);
    expect(keywords('type T = t;')).toEqual(['type']);

    for (const code of [
      'own + own * own',
      'own.x + own.m() + own?.y',
      'own(1); own(1, 2) == own[0]',
      'own = 2; own += 1; own',
      'own as B; own is int',
      'own-price = 1',
      'match (c) { own => 1, own[] => 2, own.X => 3 }',
      'function f(own: int, global: C, type: own) -> own { 1 }',
      'type = 2; type + type.x; type(1); type is int',
      'global = 2; global + global.x + global(1)',
      'const = 2; const + 1; let + 1',
    ]) {
      expect(keywords(code), code).toEqual([]);
    }
  });

  it('reads the ownership words as keywords only where they say something', () => {
    const keywords = keywordsIn(
      /^(?:own|borrow|borrow mut|mut|last|once|lends|lends mut|drop|lend|binding_lifetime)$/,
    );

    for (const [code, words] of [
      ['borrow x = 1;', ['borrow']],
      ['borrow mut x: int = 1;', ['borrow mut']],
      ['borrow mut = c;', ['borrow']],
      ['borrow [mut a, .., mut b] = xs;', ['borrow', 'mut', 'mut']],
      ['borrow C { a, mut b, c: mut d } = c;', ['borrow', 'mut', 'mut']],
      ['if (borrow (a, (mut b, _: int)) = p) { }', ['borrow', 'mut']],
      ['for (borrow mut item in xs) { }', ['borrow mut']],
      ['match (c) { borrow mut d: D => 1 }', ['borrow mut']],
      ['f(mut a, b = own c.d);', ['mut', 'own']],
      ['C { a: own b, c: mut d }', ['own', 'mut']],
      ['drop x;', ['drop']],
      ['match (c) { _ => lend x }', ['lend']],
      ['(binding_lifetime cart).level', ['binding_lifetime']],
      ['class C { mut a: int[] }', ['mut']],
      ['function f(last self, own a: A) { }', ['last', 'own']],
      ['type T = (mut a: A, own B) -> void', ['mut', 'own']],
      ['type T = mut (int) -> once () -> int', ['mut', 'once']],
      ['type T = (mut ((int) -> void)) -> int', ['mut']],
      ['type T = (own (mut (int) -> void)) -> int', ['own', 'mut']],
      ['function f(a: A) -> B lends { a.b } { a.b }', ['lends']],
      ['function f(a: A) -> B lends mut { mut a } { a }', ['lends mut', 'mut']],
      ['f((c) -> lends { c } { c })', ['lends']],
      ['f((x) -> |mut a, own b.c| { x })', ['mut', 'own']],
      ['spawn |own a| { a }', ['own']],
    ] as const) {
      expect(keywords(code), code).toEqual(words);
    }

    for (const code of [
      'borrow + borrow * borrow.x + borrow(1)',
      'borrow = 2; borrow[0] == borrow',
      'borrow as B',
      'mut + mut.x; mut(1); f(mut, own)',
      'once(1); last(self); a.last',
      'drop(x); drop = drop + 1; file.drop()',
      'lend[0]; lend(1) + lend; lend as B',
      'binding_lifetime(x).level',
      'match (c) { borrow => 1, borrow[] => 2, mut => 3, mut[] => 4 }',
      'class C { mut: int, last: once, lends: int, drop: int }',
      'type T = (mut: int, own?: int) -> void',
      'function f(mut: int, last: int, borrow: A) -> lends { lends }',
      'C { own, mut: mut }',
      'a | mut',
    ]) {
      expect(keywords(code), code).toEqual([]);
    }
  });

  it('treats tuple slots as member names, not numbers', () => {
    const numbers = (code: string) =>
      [
        ...hljs
          .highlight(code, { language: 'baml' })
          .value.matchAll(/<span class="hljs-number">([^<]*)<\/span>/g),
      ].map((m) => m[1]);

    expect(numbers('t.0')).toEqual([]);
    // The lexer reads `0.1` as one float; it is still two slots.
    expect(numbers('t?.0.1')).toEqual([]);
    expect(numbers('`${t.1}`')).toEqual([]);
    expect(numbers('xs[0].1 + 1.5')).toEqual(['0', '1.5']);
    expect(numbers('[1..2]')).toEqual(['1', '2']);
  });

  it('highlights only the escapes the compiler accepts', () => {
    const escapes = (code: string) =>
      [
        ...hljs
          .highlight(code, { language: 'baml' })
          .value.matchAll(/<span class="hljs-char escape_">([^<]*)<\/span>/g),
      ].map((m) => m[1]);

    expect(escapes(String.raw`"\n\x41\u{1F600}\d\xE9"`)).toEqual([
      String.raw`\n`,
      String.raw`\x41`,
      String.raw`\u{1F600}`,
    ]);
    expect(escapes(String.raw`b"\xFF\u{E9}"`)).toEqual([String.raw`\xFF`]);
    // Raw strings have no escapes, and `\"` does not close them.
    const raw = hljs.highlight(String.raw`own p = r"\d\"x"; p`, {
      language: 'baml',
    });
    expect(raw.value).toContain(
      '<span class="hljs-string">r&quot;\\d\\&quot;x&quot;</span>',
    );
    // The same holds for raw and byte strings inside an interpolation.
    expect(escapes(String.raw`own s = ` + '`${r"\\n"} ${b"\\xFF"}`;')).toEqual([
      String.raw`\xFF`,
    ]);
  });

  it('tracks nested braces inside backtick ${...} interpolation', () => {
    const code = 'own msg = `result: ${if ok { "yes" } else { "no" }} done`;';

    const { value, illegal } = hljs.highlight(code, { language: 'baml' });
    expect(illegal).toBe(false);

    // The interpolation must stay open across the inner `{ "yes" }` block:
    // `else` sits between the nested blocks, so it only gets a keyword span if
    // the first inner `}` did not close the subst early.
    expect(value).toContain('<span class="hljs-keyword">if</span>');
    expect(value).toContain('<span class="hljs-keyword">else</span>');
    expect(value).toContain('<span class="hljs-string">&quot;yes&quot;</span>');
    expect(value).toContain('<span class="hljs-string">&quot;no&quot;</span>');

    // The subst closes on its balancing `}`, leaving ` done` and the closing
    // backtick inside the string scope.
    expect(value).toMatch(/}<\/span> done`<\/span>;$/);
  });

  for (const fixture of fixtures) {
    const name = fixtureName(fixture);

    it(`highlights ${name}`, async () => {
      const source = readFileSync(fixture, 'utf8');

      // (a) must not throw
      const result = hljs.highlight(source, { language: 'baml' });

      // (b) the definition uses no `illegal` patterns, so nothing may ever be
      // flagged illegal
      expect(result.illegal).toBe(false);

      // (c) showcase-style fixtures must produce positive relevance
      if (isShowcase(name)) {
        expect(result.relevance).toBeGreaterThan(0);
      }

      if (SNAPSHOT_FIXTURES.has(name)) {
        await expect(result.value).toMatchFileSnapshot(
          join(snapshotsDir, `${name}.html`),
        );
      }
    });
  }
});
