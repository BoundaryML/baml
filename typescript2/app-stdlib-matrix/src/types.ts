export type PathStep = string | ImplStep;

export interface ImplStep {
  base: string;
  interface: string[];
}

export interface SignatureArg {
  name: string;
  ty: string;
}

export interface SymbolSignature {
  display: string;
  generic_params: string[];
  args: SignatureArg[];
  kwargs: Record<string, string>;
  returns: string;
  errors: string;
}

export interface BamlSymbol {
  id: string;
  declared_by: string | null;
  symbol: PathStep[];
  display: string;
  kind: string;
  origin: string;
  generics: string[];
  ty: string | null;
  resolved: string | null;
  default: string | null;
  references: string[];
  signature: SymbolSignature | null;
  doc: string | null;
}

export interface TsSymbol {
  id: string;
  symbol: string[];
  display: string;
  kind: string;
  origin: string;
  signature: string;
  doc: string | null;
  since: string;
  references: string[];
}

export interface CodeExample {
  typescript: string;
  baml: string;
  note: string | null;
}

export interface Judgement {
  ts: string;
  baml: string[];
  verdict: 'match' | 'divergent' | 'unnecessary' | 'none';
  basis: string;
  confidence: string | null;
  reason: string | null;
  divergence: string | null;
  rejected: string[];
  verified: boolean;
  example: CodeExample | null;
}

export interface PassFailure {
  pass: string;
  subject: string;
  reason: string;
}

export interface MatrixProvenance {
  baml_surface_sha256: string;
  export_format_version: number;
  typescript_version: string;
  types_node_version: string | null;
}

export interface MatrixCounts {
  baml_symbols: number;
  ts_symbols: number;
  judgements: number;
  matched: number;
  unnecessary: number;
  unmatched: number;
  unjudged: number;
  baml_unclaimed: number;
}

export interface SymbolMatrix {
  format_version: number;
  provenance: MatrixProvenance;
  baml: BamlSymbol[];
  ts: TsSymbol[];
  judgements: Judgement[];
  failures: PassFailure[];
  counts: MatrixCounts;
}

export type Side = 'baml' | 'ts';

export class Links {
  readonly fromBaml = new Map<number, Judgement[]>();
  readonly fromTs = new Map<number, Judgement[]>();

  constructor(matrix: SymbolMatrix) {
    const bamlIndex = indexById(matrix.baml);
    const tsIndex = indexById(matrix.ts);
    for (const judgement of matrix.judgements ?? []) {
      const from = tsIndex.get(judgement.ts);
      if (from !== undefined) push(this.fromTs, from, judgement);
      for (const id of judgement.baml) {
        const to = bamlIndex.get(id);
        if (to !== undefined) push(this.fromBaml, to, judgement);
      }
    }
  }

  for(side: Side, index: number): Judgement[] {
    return (side === 'baml' ? this.fromBaml : this.fromTs).get(index) ?? [];
  }
}

export type SymbolState =
  | 'match'
  | 'divergent'
  | 'unnecessary'
  | 'none'
  | 'unjudged';

const RANK: Record<string, number> = {
  divergent: 4,
  match: 3,
  none: 1,
  unnecessary: 2,
};

export function stateOf(links: Links, side: Side, index: number): SymbolState {
  let strongest: SymbolState = 'unjudged';
  let rank = 0;
  for (const judgement of links.for(side, index)) {
    const candidate = RANK[judgement.verdict] ?? 0;
    if (candidate > rank) {
      rank = candidate;
      strongest = judgement.verdict;
    }
  }
  return side === 'baml' && strongest === 'unnecessary' ? 'match' : strongest;
}

export function countNodes(nodes: TreeNode[]): number {
  let total = 0;
  for (const node of nodes) total += 1 + countNodes(node.children);
  return total;
}

function indexById(symbols: Array<{ id: string }>): Map<string, number> {
  const byId = new Map<string, number>();
  symbols.forEach((symbol, index) => byId.set(symbol.id, index));
  return byId;
}

function push(map: Map<number, Judgement[]>, key: number, link: Judgement) {
  const bucket = map.get(key);
  if (bucket) bucket.push(link);
  else map.set(key, [link]);
}

export interface TreeNode {
  index: number;
  symbol: BamlSymbol | TsSymbol;
  children: TreeNode[];
}

const MEMBER_ORIGINS = new Set([
  'method',
  'static_method',
  'field',
  'variant',
  'assoc_type',
]);

function isMember(symbol: BamlSymbol): boolean {
  return MEMBER_ORIGINS.has(symbol.origin);
}

function containerKey(path: string[]): string {
  return `${path[0] ?? ''}\u001f${path[1] ?? ''}`;
}

function pathNames(symbol: BamlSymbol): string[] {
  return symbol.symbol.filter(
    (step): step is string => typeof step === 'string',
  );
}

function implStepOf(symbol: BamlSymbol): ImplStep | undefined {
  const head = symbol.symbol[0];
  return head && typeof head !== 'string' ? head : undefined;
}

function implBaseKey(base: string): string {
  const trimmed = base.trim();
  if (trimmed.endsWith('[]')) return 'T[]';
  if (trimmed.startsWith('map<')) return 'map<K, V>';
  const cut = trimmed.indexOf('<');
  return (cut < 0 ? trimmed : trimmed.slice(0, cut)).trim();
}

export function buildGroups(
  side: Side,
  symbols: Array<BamlSymbol | TsSymbol>,
): Array<[string, TreeNode[]]> {
  const nodes: TreeNode[] = symbols.map((symbol, index) => ({
    children: [],
    index,
    symbol,
  }));

  const grouped = new Map<string, TreeNode[]>();
  const add = (key: string, node: TreeNode) => {
    const bucket = grouped.get(key);
    if (bucket) bucket.push(node);
    else grouped.set(key, [node]);
  };

  if (side === 'ts') {
    const containers = new Map<string, TreeNode>();
    for (const node of nodes) {
      const symbol = node.symbol as TsSymbol;
      if (symbol.origin === 'container') {
        containers.set(containerKey(symbol.symbol), node);
      }
    }
    for (const node of nodes) {
      const symbol = node.symbol as TsSymbol;
      const module = symbol.symbol[0] ?? '(unknown)';
      const parent =
        symbol.symbol.length >= 3
          ? containers.get(containerKey(symbol.symbol))
          : undefined;
      if (parent) parent.children.push(node);
      else add(module, node);
    }
    return sorted(grouped);
  }

  const byPath = new Map<string, TreeNode>();
  const byDisplay = new Map<string, TreeNode>();
  for (const node of nodes) {
    const symbol = node.symbol as BamlSymbol;
    if (symbol.origin === 'type') {
      byPath.set(pathNames(symbol).join('.'), node);
      byDisplay.set(symbol.display, node);
    }
  }

  const typeOf = (symbol: BamlSymbol): TreeNode | undefined => {
    const impl = implStepOf(symbol);
    if (impl) {
      const key = implBaseKey(impl.base);
      return byPath.get(key) ?? byDisplay.get(key);
    }
    return isMember(symbol)
      ? byPath.get(pathNames(symbol).slice(0, -1).join('.'))
      : undefined;
  };

  for (const node of nodes) {
    const symbol = node.symbol as BamlSymbol;
    const parent = typeOf(symbol);
    if (parent) {
      parent.children.push(node);
      continue;
    }
    const impl = implStepOf(symbol);
    if (impl) {
      add(`${impl.base} as ${impl.interface.join('.')}`, node);
      continue;
    }
    const names = pathNames(symbol);
    const depth = names.length - (isMember(symbol) ? 2 : 1);
    add(
      depth > 0 ? names.slice(0, depth).join('.') : (names[0] ?? '(root)'),
      node,
    );
  }

  return sorted(grouped);
}

function sorted(grouped: Map<string, TreeNode[]>): Array<[string, TreeNode[]]> {
  return [...grouped.entries()].sort(([a], [b]) => a.localeCompare(b));
}
