import {
  html,
  LitElement,
  nothing,
  type PropertyValues,
  type TemplateResult,
} from 'lit';
import { compositionBar } from '../composition';
import {
  dispatchGoto,
  flash,
  type GotoTarget,
  SymbolIndex,
} from '../navigation';
import { bamlSignature, tsSignature } from '../signature';
import {
  type BamlSymbol,
  type Judgement,
  type Links,
  type Side,
  type SymbolMatrix,
  type SymbolState,
  stateOf,
  type TreeNode,
  type TsSymbol,
} from '../types';

const SECTION = (label: string) => html`<h4
  class="mt-3 mb-1 text-[0.68rem] font-semibold tracking-wider text-zinc-500 uppercase"
>
  ${label}
</h4>`;

const BASIS: Record<string, string> = {
  model: 'judged by a model',
  'no-candidates': 'nothing comparable exists to consider',
};

function swatchFor(state: SymbolState, side: Side): readonly [string, string] {
  const own = side === 'ts' ? 'swatch-ts' : 'swatch-baml';
  const other = side === 'ts' ? 'swatch-baml' : 'swatch-ts';
  switch (state) {
    case 'match':
      return [other, 'present in both'];
    case 'divergent':
      return ['swatch-striped', 'present in both, reached differently'];
    case 'unnecessary':
      return ['swatch-unnecessary', 'unnecessary in BAML'];
    case 'none':
      return [own, 'no BAML counterpart'];
    default:
      return side === 'ts'
        ? ['swatch-unjudged-ts', 'not yet judged']
        : [own, 'no judgement names it'];
  }
}

export class MatrixSymbolElement extends LitElement {
  static properties = {
    depth: { type: Number },
    links: { attribute: false },
    matrix: { attribute: false },
    node: { attribute: false },
    open: { state: true, type: Boolean },
    scale: { type: Number },
    side: {},
    target: { attribute: false },
  };

  declare side: Side;
  declare node: TreeNode;
  declare links: Links;
  declare matrix: SymbolMatrix;
  declare target: GotoTarget | null;
  declare depth: number;
  declare open: boolean;
  declare scale: number;
  #focused = -1;

  constructor() {
    super();
    this.side = 'baml';
    this.target = null;
    this.depth = 0;
    this.open = false;
    this.scale = 0;
  }

  protected willUpdate(changed: PropertyValues) {
    if (changed.has('target') && this.target) this.open = true;
  }

  protected updated() {
    const target = this.target;
    if (!target || target.path.length !== this.depth + 1) return;
    if (target.nonce === this.#focused) return;
    this.#focused = target.nonce;
    this.scrollIntoView({ behavior: 'smooth', block: 'center' });
    flash(this);
  }

  private targetFor(child: TreeNode): GotoTarget | null {
    return this.target?.path[this.depth + 1] === child.index
      ? this.target
      : null;
  }

  private toggle() {
    if (!this.expandable) return;
    this.open = !this.open;
  }

  private key(event: KeyboardEvent) {
    if (event.key !== 'Enter' && event.key !== ' ') return;
    event.preventDefault();
    this.toggle();
  }

  private get symbol(): BamlSymbol | TsSymbol {
    return this.node.symbol;
  }

  private get own(): Judgement[] {
    return this.links.for(this.side, this.node.index);
  }

  private get counterparts(): Judgement[] {
    return this.own.filter(
      (judgement) =>
        judgement.verdict === 'match' || judgement.verdict === 'divergent',
    );
  }

  protected createRenderRoot() {
    return this;
  }

  private get swatch(): readonly [string, string] {
    return swatchFor(
      stateOf(this.links, this.side, this.node.index),
      this.side,
    );
  }

  private signatureOf(symbol: BamlSymbol | TsSymbol, side: Side): string {
    return side === 'ts'
      ? ((symbol as TsSymbol).signature.split('\n')[0] ?? '')
      : ((symbol as BamlSymbol).signature?.display ?? '');
  }

  private get facts(): string {
    return this.side === 'ts' ? `since ${(this.symbol as TsSymbol).since}` : '';
  }

  private get expandable(): boolean {
    return (
      (this.symbol.doc?.length ?? 0) > 0 ||
      this.facts.length > 0 ||
      this.own.length > 0 ||
      this.node.children.length > 0
    );
  }

  render() {
    const [swatchClass, swatchLabel] = this.swatch;
    const expandable = this.expandable;
    return html`
      <div
        role=${expandable ? 'button' : nothing}
        tabindex=${expandable ? '0' : nothing}
        class="grid cursor-default grid-cols-[auto_1rem_1fr] items-baseline gap-2.5 py-1.5
               pr-3 text-left focus-visible:outline-2 focus-visible:-outline-offset-2
               focus-visible:outline-blue-500 ${
                 expandable ? 'hover:bg-zinc-100 dark:hover:bg-zinc-900' : ''
               }"
        aria-expanded=${expandable ? this.open : nothing}
        style=${`padding-left: ${0.75 + this.depth * 1.25}rem`}
        @click=${this.toggle}
        @keydown=${this.key}
      >
        <span
          aria-hidden="true"
          class="self-center text-[0.7rem] text-zinc-500 ${
            this.open ? 'rotate-90' : ''
          } ${expandable ? '' : 'invisible'}"
          >▶</span
        >
        <span
          role="img"
          class="size-3.5 self-center ${swatchClass}"
          aria-label=${swatchLabel}
          title=${swatchLabel}
        ></span>
        <span class="flex min-w-0 items-baseline gap-3">
          <span class="min-w-0 flex-1">
            ${
              this.side === 'baml'
                ? bamlSignature(this.symbol as BamlSymbol, this.matrix)
                : tsSignature(this.symbol as TsSymbol, this.matrix)
            }
          </span>
          ${
            this.node.children.length > 0
              ? compositionBar(
                  this.node.children,
                  this.links,
                  this.side,
                  this.scale,
                  'row',
                )
              : nothing
          }
        </span>
      </div>
      ${this.open ? this.body() : nothing}
      ${
        this.open && this.node.children.length > 0
          ? html`<div>
            ${this.node.children.map(
              (child) => html`
                <matrix-symbol
                  class="block border-t border-zinc-200 dark:border-zinc-800"
                  .side=${this.side}
                  .node=${child}
                  .links=${this.links}
                  .matrix=${this.matrix}
                  .scale=${this.scale}
                  .target=${this.targetFor(child)}
                  .depth=${this.depth + 1}
                ></matrix-symbol>
              `,
            )}
          </div>`
          : nothing
      }
    `;
  }

  private get absences(): Judgement[] {
    return this.own.filter((judgement) => judgement.verdict === 'none');
  }

  private get unnecessary(): Judgement[] {
    return this.own.filter((judgement) => judgement.verdict === 'unnecessary');
  }

  private body(): TemplateResult | typeof nothing {
    const doc = this.symbol.doc;
    const facts = this.facts;
    if (!doc && facts.length === 0 && this.own.length === 0) return nothing;
    const other = this.side === 'baml' ? 'TypeScript' : 'BAML';
    return html`
      <div class="pt-0.5 pr-3 pb-3 pl-10">
        ${doc ? html`<p class="my-0.5 text-sm whitespace-pre-wrap">${doc}</p>` : nothing}
        ${
          facts.length > 0
            ? html`<p class="my-1 font-mono text-xs text-zinc-500">${facts}</p>`
            : nothing
        }
        ${
          this.counterparts.length > 0
            ? html`
              ${SECTION(other)}
              ${this.counterparts.map((link) => this.judgement(link))}
            `
            : nothing
        }
        ${
          this.unnecessary.length > 0
            ? html`
              ${SECTION('unnecessary in BAML')}
              ${this.unnecessary.map((link) => this.judgement(link))}
            `
            : nothing
        }
        ${this.absences.map((judgement) => this.absence(judgement, other))}
      </div>
    `;
  }

  private example(judgement: Judgement): TemplateResult | typeof nothing {
    const example = judgement.example;
    if (!example) return nothing;
    const pane = (label: string, code: string) => html`<div class="min-w-0">
      <div class="mb-0.5 text-[0.62rem] tracking-wider text-zinc-500 uppercase">${label}</div>
      <pre
        class="overflow-x-auto rounded bg-zinc-100 px-2 py-1.5 font-mono
               text-[0.75rem] whitespace-pre dark:bg-zinc-900"
      ><code>${code}</code></pre>
    </div>`;
    return html`
      <div class="my-1.5 grid gap-2 sm:grid-cols-2">
        ${pane('TypeScript', example.typescript)} ${pane('BAML', example.baml)}
      </div>
      ${
        example.note
          ? html`<p class="my-1 text-xs text-zinc-500">${example.note}</p>`
          : nothing
      }
    `;
  }

  private absence(judgement: Judgement, other: string): TemplateResult {
    return html`
      ${SECTION(`no ${other} counterpart`)}
      <p class="my-1 text-sm text-zinc-600 dark:text-zinc-400">
        ${judgement.reason ?? 'no reason recorded'}
      </p>
      ${
        judgement.rejected.length > 0
          ? html`<div class="my-1 text-xs text-zinc-500">
            considered and refused:
            ${judgement.rejected.map(
              (id, index) =>
                html`${index > 0 ? ', ' : ''}<span class="font-mono">${id}</span>`,
            )}
          </div>`
          : nothing
      }
      ${this.example(judgement)} ${this.provenance(judgement)}
    `;
  }

  private provenance(judgement: Judgement): TemplateResult {
    const parts: string[] = [BASIS[judgement.basis] ?? judgement.basis];
    if (judgement.confidence) parts.push(`${judgement.confidence} confidence`);
    parts.push(judgement.verified ? 'checked by a second pass' : 'unchecked');
    return html`<p class="my-1 text-[0.68rem] text-zinc-500">${parts.join(' · ')}</p>`;
  }

  private facing(link: Judgement): string[] {
    return this.side === 'baml' ? [link.ts] : link.baml;
  }

  private judgement(link: Judgement): TemplateResult {
    const otherSide: Side = this.side === 'baml' ? 'ts' : 'baml';
    const symbols: Array<BamlSymbol | TsSymbol> =
      otherSide === 'ts' ? this.matrix.ts : this.matrix.baml;
    const found = this.facing(link)
      .map((wanted) =>
        symbols.findIndex((candidate) => candidate.id === wanted),
      )
      .filter((index) => index >= 0);
    return html`
      <div class="my-1">
        ${found.map((index) => {
          const symbol = symbols[index];
          if (!symbol) return nothing;
          return html`<div class="mb-1">
            <div class="font-mono text-[0.8rem]">
              ${this.crossLink(otherSide, index, symbol.display)}
            </div>
            <div class="font-mono text-xs text-zinc-500">
              ${this.signatureOf(symbol, otherSide)}
            </div>
          </div>`;
        })}
        ${
          link.verdict === 'divergent'
            ? html`<p
              class="my-1 border-l-2 border-amber-400/70 pl-2 text-sm
                     text-zinc-700 dark:border-amber-500/60 dark:text-zinc-300"
            >
              ${link.divergence ?? 'the two differ, but how was not recorded'}
            </p>`
            : nothing
        }
        ${
          link.reason
            ? html`<p class="my-1 text-sm text-zinc-600 dark:text-zinc-400">${link.reason}</p>`
            : nothing
        }
        ${this.example(link)} ${this.provenance(link)}
      </div>
    `;
  }

  private crossLink(
    side: Side,
    index: number,
    label: string,
  ): TemplateResult | string {
    const symbols = SymbolIndex.for(this.matrix);
    const ref = symbols.place(side, index);
    if (!ref) return label;
    const address = symbols.addressOf(ref);
    return html`<a
      class="cursor-pointer underline-offset-2 hover:underline"
      href=${address === null ? nothing : `#${side}/${encodeURIComponent(address)}`}
      title=${`Go to this symbol in the ${side === 'baml' ? 'BAML' : 'TypeScript'} view`}
      @click=${(event: MouseEvent) => {
        event.preventDefault();
        dispatchGoto(event.currentTarget as Element, ref, address);
      }}
      >${label}</a
    >`;
  }
}

customElements.define('matrix-symbol', MatrixSymbolElement);
