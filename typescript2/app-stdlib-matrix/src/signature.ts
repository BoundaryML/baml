import { html, nothing, type TemplateResult } from 'lit';
import { dispatchGoto, type Ref, SymbolIndex, tokenize } from './navigation';
import type { BamlSymbol, Side, SymbolMatrix, TsSymbol } from './types';

const KEYWORD = 'text-violet-600 dark:text-violet-400';
const NAME = 'text-zinc-900 dark:text-zinc-100';
const TYPE = 'text-teal-700 dark:text-teal-400';
const MUTED = 'text-zinc-600 dark:text-zinc-400';
const PATH = MUTED;
const PARAM = MUTED;
const PUNCT = 'text-zinc-400 dark:text-zinc-600';

interface Refs {
  index: SymbolIndex;
  side: Side;
  targets: Map<string, Ref>;
}

function targetsOf(
  symbol: BamlSymbol | TsSymbol,
  side: Side,
  matrix: SymbolMatrix,
): Map<string, Ref> {
  const index = SymbolIndex.for(matrix);
  const targets = new Map<string, Ref>();
  for (const id of symbol.references) {
    const ref = index.byId(side, id);
    if (!ref) continue;
    targets.set(id.includes(':') ? id.slice(id.indexOf(':') + 1) : id, ref);
    const display = index.displayOf(side, id);
    if (display === null) continue;
    targets.set(display, ref);
    const head = display.indexOf('<');
    if (head > 0) targets.set(display.slice(0, head), ref);
  }
  return targets;
}

function activate(event: MouseEvent, ref: Ref, address: string | null) {
  event.preventDefault();
  if (!event.metaKey && !event.ctrlKey) return;
  event.stopPropagation();
  dispatchGoto(event.currentTarget as Element, ref, address);
}

function activateByKey(event: KeyboardEvent, ref: Ref, address: string | null) {
  if (event.key !== 'Enter') return;
  event.preventDefault();
  event.stopPropagation();
  dispatchGoto(event.currentTarget as Element, ref, address);
}

function reference(name: string, refs: Refs): TemplateResult | string {
  const ref = refs.targets.get(name);
  if (!ref) return name;
  const address = refs.index.addressOf(ref);
  return html`<a
    class="type-ref"
    href=${address === null ? nothing : `#${ref.side}/${encodeURIComponent(address)}`}
    @click=${(event: MouseEvent) => activate(event, ref, address)}
    @keydown=${(event: KeyboardEvent) => activateByKey(event, ref, address)}
    >${name}</a
  >`;
}

function typeText(text: string, refs: Refs): Array<TemplateResult | string> {
  return tokenize(text).map((token) =>
    token.ident ? reference(token.text, refs) : token.text,
  );
}

export function qualify(symbol: BamlSymbol): { path: string; name: string } {
  const names = symbol.symbol.filter((s): s is string => typeof s === 'string');
  const display = symbol.display;
  const dot = display.lastIndexOf('.');
  const own = dot < 0 ? display : display.slice(dot + 1);

  if (symbol.symbol.length > 0 && typeof symbol.symbol[0] !== 'string') {
    return { name: own, path: display.slice(0, display.length - own.length) };
  }

  const last = names.at(-1);
  const normalized =
    last !== undefined && last !== own && !display.includes('.');
  if (normalized) return { name: display, path: '' };

  const qualifiedPath = names.slice(0, -1).join('.');
  const prefix = qualifiedPath.length > 0 ? `${qualifiedPath}.` : '';
  if (dot >= 0) {
    const owner = display.slice(0, dot);
    const ownerNames = names.slice(0, -1);
    const ownerLast = ownerNames.at(-1);
    if (ownerLast !== undefined && ownerLast !== owner) {
      return { name: own, path: `${owner}.` };
    }
  }
  return { name: own, path: prefix };
}

function typeName(name: string): TemplateResult {
  if (name.endsWith('[]')) {
    return html`<span class=${TYPE}>${name.slice(0, -2)}</span
      ><span class=${PUNCT}>[]</span>`;
  }
  const open = name.indexOf('<');
  if (open > 0 && name.endsWith('>')) {
    const base = name.slice(0, open);
    const args = splitArguments(name.slice(open + 1, -1));
    return html`<span class="${NAME} font-medium">${base}</span
      ><span class=${PUNCT}>&lt;</span
      >${args.map(
        (arg, index) =>
          html`${index > 0 ? html`<span class=${PUNCT}>, </span>` : nothing}<span class=${TYPE}
            >${arg.trim()}</span
          >`,
      )}<span class=${PUNCT}>&gt;</span>`;
  }
  return html`<span class="${NAME} font-medium">${name}</span>`;
}

function splitArguments(text: string): string[] {
  const args: string[] = [];
  let depth = 0;
  let current = '';
  for (const char of text) {
    if (char === '<') depth += 1;
    else if (char === '>') depth -= 1;
    if (char === ',' && depth === 0) {
      args.push(current);
      current = '';
      continue;
    }
    current += char;
  }
  args.push(current);
  return args;
}

function spellsOwnGenerics(name: string): boolean {
  return name.endsWith('[]') || (name.includes('<') && name.endsWith('>'));
}

export function bamlSignature(
  symbol: BamlSymbol,
  matrix: SymbolMatrix,
): TemplateResult {
  const { path, name } = qualify(symbol);
  const signature = symbol.signature;
  const declared = spellsOwnGenerics(name) ? [] : symbol.generics;
  const refs: Refs = {
    index: SymbolIndex.for(matrix),
    side: 'baml',
    targets: targetsOf(symbol, 'baml', matrix),
  };
  return html`<span class="font-mono text-[0.82rem] break-words"
    ><span class=${KEYWORD}>${symbol.kind}</span> <span class=${PATH}>${path}</span
    >${typeName(name)}${generics(declared, refs)}${annotation(symbol, refs)}${equated(
      symbol,
      refs,
    )}${
      signature
        ? html`${params(symbol, refs)}${returns(signature.returns, refs)}${throwsOf(
            signature.errors,
            refs,
          )}`
        : nothing
    }</span
  >`;
}

function annotation(symbol: BamlSymbol, refs: Refs) {
  const ty = symbol.ty;
  if (ty === null || ty === undefined) return nothing;
  return html`<span class=${PUNCT}>: </span
    ><span class=${TYPE}>${typeText(ty, refs)}</span>`;
}

function equated(symbol: BamlSymbol, refs: Refs) {
  const ty = symbol.resolved ?? symbol.default;
  if (ty === null || ty === undefined) return nothing;
  return html`<span class=${PUNCT}> = </span
    ><span class=${TYPE}>${typeText(ty, refs)}</span>`;
}

function generics(params: string[], refs: Refs) {
  if (params.length === 0) return nothing;
  return html`<span class=${PUNCT}>&lt;</span
    >${params.map((param, index) => {
      const { name, bound } = declaredParam(param);
      return html`${index > 0 ? html`<span class=${PUNCT}>, </span>` : nothing}<span
          class=${TYPE}
          >${name}</span
        >${
          bound === null
            ? nothing
            : html`<span class=${PUNCT}>: </span
              ><span class=${TYPE}>${typeText(bound, refs)}</span>`
        }`;
    })}<span class=${PUNCT}>&gt;</span>`;
}

function declaredParam(param: string): { name: string; bound: string | null } {
  const cut = param.indexOf(':');
  if (cut < 0) return { bound: null, name: param.trim() };
  return {
    bound: param.slice(cut + 1).trim(),
    name: param.slice(0, cut).trim(),
  };
}

function params(symbol: BamlSymbol, refs: Refs) {
  const signature = symbol.signature;
  if (!signature) return nothing;
  const positional = signature.args;
  const named = Object.entries(signature.kwargs);
  const all = [
    ...positional.map(({ name, ty }) => ({ name, optional: false, ty })),
    ...named.map(([name, ty]) => ({ name, optional: true, ty })),
  ];
  return html`${generics(signature.generic_params, refs)}<span class=${PUNCT}>(</span
    >${all.map(
      (
        param,
        index,
      ) => html`${index > 0 ? html`<span class=${PUNCT}>, </span>` : nothing}<span
          class=${PARAM}
          >${param.name}</span
        ><span class=${PUNCT}>: </span><span class=${TYPE}>${typeText(param.ty, refs)}</span
        >${param.optional ? html`<span class=${PUNCT}> = …</span>` : nothing}`,
    )}<span class=${PUNCT}>)</span>`;
}

function returns(ty: string, refs: Refs) {
  if (ty === 'null') return nothing;
  return html`<span class=${PUNCT}> -&gt; </span><span class=${TYPE}>${typeText(ty, refs)}</span>`;
}

function throwsOf(errors: string, refs: Refs) {
  if (errors === 'never') return nothing;
  return html` <span class=${KEYWORD}>throws</span>
    <span class=${TYPE}>${typeText(errors, refs)}</span>`;
}

function tsParts(symbol: TsSymbol): { modifiers: string; rest: string } {
  const printed = symbol.signature.split('\n')[0] ?? '';
  const name = symbol.symbol.at(-1) ?? '';
  const bare =
    name.startsWith('(') && name.endsWith(')') ? name.slice(1, -1) : name;
  const at = printed.indexOf(bare);
  if (bare.length === 0 || at < 0) return { modifiers: '', rest: printed };
  return {
    modifiers: printed.slice(0, at).trim(),
    rest: printed.slice(at + bare.length),
  };
}

function tsKeyword(symbol: TsSymbol, modifiers: string): string {
  if (modifiers.length > 0) return modifiers;
  return symbol.origin === 'property' ? 'property' : 'function';
}

export function tsSignature(
  symbol: TsSymbol,
  matrix: SymbolMatrix,
): TemplateResult {
  const steps = symbol.symbol;
  const name = steps.at(-1) ?? symbol.display;
  const container = symbol.display.endsWith(name)
    ? symbol.display.slice(0, symbol.display.length - name.length)
    : '';
  const { modifiers, rest } = tsParts(symbol);
  const refs: Refs = {
    index: SymbolIndex.for(matrix),
    side: 'ts',
    targets: targetsOf(symbol, 'ts', matrix),
  };
  return html`<span class="font-mono text-[0.82rem] break-words"
    ><span class=${KEYWORD}>${tsKeyword(symbol, modifiers)}</span> <span class=${PATH}
      >${container}</span
    ><span class="${NAME} font-medium">${name}</span
    ><span class=${TYPE}>${typeText(rest, refs)}</span></span
  >`;
}
