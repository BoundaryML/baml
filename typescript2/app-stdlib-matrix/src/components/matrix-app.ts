import { html, LitElement, nothing, type TemplateResult } from 'lit';
import { rowScaleOf } from '../composition';
import {
  GOTO_EVENT,
  type GotoDetail,
  type GotoTarget,
  type Ref,
  SymbolIndex,
} from '../navigation';
import {
  countNodes,
  Links,
  type Side,
  type SymbolMatrix,
  type TreeNode,
} from '../types';
import './matrix-group';

function legendFor(side: Side): ReadonlyArray<readonly [string, string]> {
  const shared = [
    [side === 'ts' ? 'swatch-baml' : 'swatch-ts', 'in both'],
    ['swatch-striped', 'in both, reached differently'],
  ] as const;
  return side === 'ts'
    ? [
        ...shared,
        ['swatch-ts', 'no BAML counterpart'],
        ['swatch-unnecessary', 'unnecessary in BAML'],
        ['swatch-unjudged-ts', 'not yet judged'],
      ]
    :
      [...shared, ['swatch-baml', 'no judgement names it']];
}

const REPORT_FORMAT = 2;

export function reportSource(requested: string | null): string {
  const fallback = './matrix.json';
  if (requested === null || requested.length === 0) return fallback;
  let resolved: URL;
  try {
    resolved = new URL(requested, location.href);
  } catch {
    return fallback;
  }
  if (resolved.origin !== location.origin) return fallback;
  return resolved.href;
}

export class MatrixAppElement extends LitElement {
  static properties = {
    error: { state: true },
    matrix: { state: true },
    side: { state: true },
    target: { state: true },
  };

  declare matrix: SymbolMatrix | null;
  declare side: Side;
  declare error: string | null;
  declare target: GotoTarget | null;
  #links: Links | null = null;
  #requests = 0;
  #modifier = false;

  constructor() {
    super();
    this.matrix = null;
    this.side = 'baml';
    this.error = null;
    this.target = null;
  }

  protected createRenderRoot() {
    return this;
  }

  connectedCallback() {
    super.connectedCallback();
    this.className = 'mx-auto block max-w-5xl px-4 pt-6 pb-16';
    const params = new URLSearchParams(location.search);
    const view = params.get('view');
    if (view === 'ts' || view === 'baml') this.side = view;
    this.addEventListener(GOTO_EVENT, this.#onGoto as EventListener);
    addEventListener('popstate', this.#onPopState);
    for (const event of ['keydown', 'keyup', 'mousemove'] as const) {
      addEventListener(event, this.#onModifier);
    }
    addEventListener('blur', this.#clearModifier);
    void this.#load(reportSource(params.get('src')));
  }

  disconnectedCallback() {
    super.disconnectedCallback();
    removeEventListener('popstate', this.#onPopState);
    for (const event of ['keydown', 'keyup', 'mousemove'] as const) {
      removeEventListener(event, this.#onModifier);
    }
    removeEventListener('blur', this.#clearModifier);
    this.removeEventListener(GOTO_EVENT, this.#onGoto as EventListener);
    this.#clearModifier();
  }

  #onModifier = (event: Event) => {
    const held =
      (event as KeyboardEvent | MouseEvent).metaKey === true ||
      (event as KeyboardEvent | MouseEvent).ctrlKey === true;
    if (held === this.#modifier) return;
    this.#modifier = held;
    document.documentElement.classList.toggle('mod-held', held);
  };

  #clearModifier = () => {
    this.#modifier = false;
    document.documentElement.classList.remove('mod-held');
  };

  #onGoto = (event: CustomEvent<GotoDetail>) => {
    const { ref, name } = event.detail;
    if (name !== null) {
      history.pushState(null, '', `#${ref.side}/${encodeURIComponent(name)}`);
    }
    this.#focus(ref);
  };

  #onPopState = () => {
    this.#followHash();
  };

  #focus(ref: Ref) {
    this.#select(ref.side);
    this.#requests += 1;
    this.target = { ...ref, nonce: this.#requests };
  }

  #followHash() {
    const raw = location.hash.slice(1);
    const index = this.matrix ? SymbolIndex.for(this.matrix) : null;
    if (raw.length === 0 || !index) return;
    const cut = raw.indexOf('/');
    if (cut < 0) return;
    const side = raw.slice(0, cut);
    if (side !== 'baml' && side !== 'ts') return;
    let name: string;
    try {
      name = decodeURIComponent(raw.slice(cut + 1));
    } catch {
      return;
    }
    const ref = index.resolve(side, name);
    if (ref) this.#focus(ref);
  }

  async #load(source: string) {
    try {
      const response = await fetch(source);
      if (!response.ok)
        throw new Error(`${response.status} ${response.statusText}`);
      const matrix = (await response.json()) as SymbolMatrix;
      if (matrix.format_version !== REPORT_FORMAT) {
        this.error =
          `${source} is report format v${matrix.format_version}; this page reads ` +
          `v${REPORT_FORMAT}. Rebuild it with tools/stdlib-matrix/run.`;
        return;
      }
      this.#links = new Links(matrix);
      this.matrix = matrix;
      this.#followHash();
    } catch (cause) {
      const reason = cause instanceof Error ? cause.message : String(cause);
      this.error =
        `Could not load ${source} — ${reason}. Generate a report with ` +
        'tools/stdlib-matrix/run, or point ?src= at one.';
    }
  }

  #select(side: Side) {
    if (this.side === side) return;
    this.side = side;
    const url = new URL(location.href);
    url.searchParams.set('view', side);
    history.replaceState(null, '', url);
  }

  get #groups(): Array<[string, TreeNode[]]> {
    const matrix = this.matrix;
    if (!matrix) return [];
    return SymbolIndex.for(matrix).groups(this.side);
  }

  render() {
    return html`
      <h1 class="mb-1 text-xl font-semibold">BAML ↔ TypeScript stdlib matrix</h1>
      ${this.#provenance()} ${this.#tabs()}
      <div class="mb-5 flex flex-wrap items-center gap-4 text-xs text-zinc-500">
        ${legendFor(this.side).map(
          ([cls, label]) =>
            html`<span class="flex items-center gap-1.5"
              ><i class="size-3 ${cls}"></i>${label}</span
            >`,
        )}
      </div>
      ${this.#counts()} ${this.#failures()} ${this.#body()}
    `;
  }

  #failures(): TemplateResult | typeof nothing {
    const failures = this.matrix?.failures ?? [];
    if (failures.length === 0) return nothing;
    return html`<div
      class="mb-5 rounded-lg border border-amber-400/60 bg-amber-50 px-3 py-2
             text-sm dark:border-amber-500/40 dark:bg-amber-950/30"
    >
      <p class="font-semibold">
        ${failures.length} ${failures.length === 1 ? 'call' : 'calls'} did not come back
      </p>
      <p class="mt-0.5 text-xs text-zinc-600 dark:text-zinc-400">
        Whatever those calls would have judged is unjudged below, which is
        indistinguishable from not having been reached.
      </p>
      <ul class="mt-1.5 space-y-0.5 font-mono text-xs text-zinc-600 dark:text-zinc-400">
        ${failures.map(
          (failure) =>
            html`<li>${failure.pass} · ${failure.subject} — ${failure.reason}</li>`,
        )}
      </ul>
    </div>`;
  }

  #provenance() {
    const p = this.matrix?.provenance;
    return html`<p class="mb-4 font-mono text-xs text-zinc-500">
      ${
        p
          ? [
              `BAML surface ${p.baml_surface_sha256.slice(0, 12)}…`,
              `TypeScript ${p.typescript_version}`,
              `@types/node ${p.types_node_version ?? 'absent'}`,
            ].join(' · ')
          : ''
      }
    </p>`;
  }

  #tabs() {
    return html`<div class="mb-4 flex gap-1">
      ${(
        [
          ['baml', 'BAML view'],
          ['ts', 'TypeScript view'],
        ] as const
      ).map(([side, label]) => {
        const active = this.side === side;
        return html`<button
          type="button"
          aria-pressed=${active}
          class="rounded-md px-3 py-1 text-sm focus-visible:outline-2
                 focus-visible:outline-blue-500 ${
                   active
                     ? 'bg-zinc-900 text-white dark:bg-zinc-100 dark:text-zinc-900'
                     : 'text-zinc-500 hover:bg-zinc-100 dark:hover:bg-zinc-800'
                 }"
          @click=${() => {
            this.target = null;
            this.#select(side);
          }}
        >
          ${label}
        </button>`;
      })}
    </div>`;
  }

  #counts(): TemplateResult | typeof nothing {
    const matrix = this.matrix;
    if (!matrix) return nothing;
    const c = matrix.counts;
    const parts: Array<[number, string]> =
      this.side === 'ts'
        ? [
            [c.matched, 'with a BAML counterpart'],
            [c.unnecessary, 'unnecessary in BAML'],
            [c.unmatched, 'judged to have none'],
            [c.unjudged, 'unjudged'],
          ]
        :
          [
            [c.baml_symbols - c.baml_unclaimed, 'named by a judgement'],
            [c.baml_unclaimed, 'not named by any'],
          ];
    const total = this.side === 'baml' ? c.baml_symbols : c.ts_symbols;
    return html`<p class="mb-4 text-sm">
      ${parts.map(
        ([value, label], index) =>
          html`<b class="font-semibold">${value}</b> ${label}${
            index < parts.length - 1 ? ' · ' : ''
          }`,
      )}
      of ${total} symbols
    </p>`;
  }

  #body() {
    if (this.error)
      return html`<p class="py-8 text-zinc-500">${this.error}</p>`;
    if (!this.matrix || !this.#links)
      return html`<p class="py-8 text-zinc-500">Loading…</p>`;
    const links = this.#links;
    const matrix = this.matrix;
    const groups = this.#groups;
    const scale = groups.reduce(
      (largest, [, members]) => Math.max(largest, countNodes(members)),
      0,
    );
    const rowScale = rowScaleOf(groups);
    return html`<div>
      ${groups.map(
        ([name, members]) => html`
          <matrix-group
            class="mb-1.5 block overflow-hidden rounded-lg border border-zinc-200 dark:border-zinc-800"
            .name=${name}
            .side=${this.side}
            .members=${members}
            .links=${links}
            .matrix=${matrix}
            .scale=${scale}
            .rowScale=${rowScale}
            .target=${this.target?.group === name ? this.target : null}
          ></matrix-group>
        `,
      )}
    </div>`;
  }
}

customElements.define('matrix-app', MatrixAppElement);
