import {
  type BamlSymbol,
  buildGroups,
  type Side,
  type SymbolMatrix,
  type TreeNode,
  type TsSymbol,
} from './types';

export interface Ref {
  side: Side;
  group: string;
  path: number[];
}

export interface GotoTarget extends Ref {
  nonce: number;
}

export const GOTO_EVENT = 'matrix-goto';

export interface GotoDetail {
  ref: Ref;
  name: string | null;
}

export function dispatchGoto(source: Element, ref: Ref, name: string | null) {
  source.dispatchEvent(
    new CustomEvent<GotoDetail>(GOTO_EVENT, {
      bubbles: true,
      composed: true,
      detail: { name, ref },
    }),
  );
}

export interface Token {
  ident: boolean;
  text: string;
}

const IDENT_START = /[A-Za-z_$]/;
const IDENT_PART = /[A-Za-z0-9_$]/;

export function tokenize(text: string): Token[] {
  const tokens: Token[] = [];
  let plain = '';
  let at = 0;
  const flush = () => {
    if (plain.length > 0) {
      tokens.push({ ident: false, text: plain });
      plain = '';
    }
  };
  while (at < text.length) {
    const char = text[at] as string;
    if (char === '"' || char === "'") {
      const opened = at;
      at += 1;
      while (at < text.length && text[at] !== char)
        at += text[at] === '\\' ? 2 : 1;
      at = Math.min(at + 1, text.length);
      plain += text.slice(opened, at);
      continue;
    }
    if (!IDENT_START.test(char)) {
      plain += char;
      at += 1;
      continue;
    }
    const started = at;
    while (at < text.length && IDENT_PART.test(text[at] as string)) at += 1;
    while (text[at] === '.' && IDENT_START.test(text[at + 1] ?? '')) {
      at += 1;
      while (at < text.length && IDENT_PART.test(text[at] as string)) at += 1;
    }
    flush();
    tokens.push({ ident: true, text: text.slice(started, at) });
  }
  flush();
  return tokens;
}

type NameMap = Map<string, Ref | null>;

function register(names: NameMap, key: string, ref: Ref) {
  const existing = names.get(key);
  if (existing === undefined) {
    names.set(key, ref);
    return;
  }
  if (existing === null) return;
  if (
    existing.group !== ref.group ||
    existing.path.join() !== ref.path.join()
  ) {
    names.set(key, null);
  }
}

function places(
  side: Side,
  groups: Array<[string, TreeNode[]]>,
): Map<number, Ref> {
  const found = new Map<number, Ref>();
  const walk = (group: string, nodes: TreeNode[], prefix: number[]) => {
    for (const node of nodes) {
      const path = [...prefix, node.index];
      found.set(node.index, { group, path, side });
      walk(group, node.children, path);
    }
  };
  for (const [group, nodes] of groups) walk(group, nodes, []);
  return found;
}

const CACHE = new WeakMap<SymbolMatrix, SymbolIndex>();

export class SymbolIndex {
  static for(matrix: SymbolMatrix): SymbolIndex {
    const cached = CACHE.get(matrix);
    if (cached) return cached;
    const built = new SymbolIndex(matrix);
    CACHE.set(matrix, built);
    return built;
  }

  readonly #groups: Record<Side, Array<[string, TreeNode[]]>>;
  readonly #places: Record<Side, Map<number, Ref>>;
  readonly #groupNames: Record<Side, Set<string>>;
  readonly #byId: Record<Side, Map<string, Ref>>;
  readonly #displays: Record<Side, Map<string, string>>;
  readonly #symbols: Record<Side, NameMap>;
  readonly #paths: Record<Side, Map<number, string>>;

  private constructor(matrix: SymbolMatrix) {
    this.#groups = {
      baml: buildGroups('baml', matrix.baml),
      ts: buildGroups('ts', matrix.ts),
    };
    this.#places = {
      baml: places('baml', this.#groups.baml),
      ts: places('ts', this.#groups.ts),
    };
    this.#groupNames = {
      baml: new Set(this.#groups.baml.map(([name]) => name)),
      ts: new Set(this.#groups.ts.map(([name]) => name)),
    };
    this.#byId = { baml: new Map(), ts: new Map() };
    this.#displays = { baml: new Map(), ts: new Map() };
    this.#symbols = { baml: new Map(), ts: new Map() };
    this.#paths = { baml: new Map(), ts: new Map() };
    this.#nameBaml(matrix.baml);
    this.#nameTs(matrix.ts);
  }

  #nameBaml(symbols: BamlSymbol[]) {
    symbols.forEach((symbol, index) => {
      const place = this.#places.baml.get(index);
      if (!place) return;
      this.#byId.baml.set(symbol.id, place);
      this.#displays.baml.set(symbol.id, symbol.display);
      if (symbol.symbol.some((step) => typeof step !== 'string')) return;
      const dotted = (symbol.symbol as string[]).join('.');
      this.#paths.baml.set(index, dotted);
      register(this.#symbols.baml, dotted, place);
    });
  }

  #nameTs(symbols: TsSymbol[]) {
    symbols.forEach((symbol, index) => {
      const place = this.#places.ts.get(index);
      if (!place) return;
      this.#byId.ts.set(symbol.id, place);
      this.#displays.ts.set(symbol.id, symbol.display);
      this.#paths.ts.set(index, symbol.id);
      register(this.#symbols.ts, symbol.id, place);
    });
  }

  groups(side: Side): Array<[string, TreeNode[]]> {
    return this.#groups[side];
  }

  place(side: Side, index: number): Ref | null {
    return this.#places[side].get(index) ?? null;
  }

  byId(side: Side, id: string): Ref | null {
    return this.#byId[side].get(id) ?? this.#groupRef(side, id);
  }

  displayOf(side: Side, id: string): string | null {
    return this.#displays[side].get(id) ?? null;
  }

  resolve(side: Side, name: string): Ref | null {
    return this.#symbols[side].get(name) ?? this.#groupRef(side, name);
  }

  #groupRef(side: Side, name: string): Ref | null {
    return this.#groupNames[side].has(name)
      ? { group: name, path: [], side }
      : null;
  }

  addressOf(ref: Ref): string | null {
    const last = ref.path.at(-1);
    if (last !== undefined) return this.nameOf(ref.side, last);
    return this.#groupNames[ref.side].has(ref.group) ? ref.group : null;
  }

  nameOf(side: Side, index: number): string | null {
    const dotted = this.#paths[side].get(index);
    const place = this.#places[side].get(index);
    if (dotted === undefined || !place) return null;
    const resolved = this.resolve(side, dotted);
    return resolved &&
      resolved.group === place.group &&
      resolved.path.join() === place.path.join()
      ? dotted
      : null;
  }
}

export function flash(element: HTMLElement) {
  element.classList.remove('goto-flash');
  void element.offsetWidth;
  element.classList.add('goto-flash');
}
