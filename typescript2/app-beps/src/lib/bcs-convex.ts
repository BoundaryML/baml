// The server's calls to the BCS Convex functions, with the secret they require. Server only:
// the secret never reaches the browser.
import { ConvexHttpClient } from "convex/browser";
import { ConvexError } from "convex/values";
import type { BcsFailure } from "../../convex/bcs";

export type { BcsFailure };

export type BcsResult<T> = { ok: true; value: T } | { ok: false; failure: BcsFailure };

/** The secret Convex's server-only functions require; empty, which they refuse, when not set. */
export function serverSecret(): string {
  // Trimmed, as Convex trims its copy: a pasted secret often gains a trailing newline.
  return process.env.BCS_CONVEX_SECRET?.trim() ?? "";
}

/**
 * Runs `call` against Convex with the server secret. A refusal the BCS functions explain (not set
 * up, stale save, no such proposal, bad input) comes back as a failure to show; anything else is
 * thrown, as a bug.
 */
export async function bcsCall<T>(
  call: (convex: ConvexHttpClient, secret: string) => Promise<T>
): Promise<BcsResult<T>> {
  const url = process.env.NEXT_PUBLIC_CONVEX_URL;
  const secret = serverSecret();
  if (!url || !secret) {
    const missing = !url ? "NEXT_PUBLIC_CONVEX_URL" : "BCS_CONVEX_SECRET";
    return {
      ok: false,
      failure: { kind: "not_configured", message: `${missing} is not set on the site.` },
    };
  }
  try {
    return { ok: true, value: await call(new ConvexHttpClient(url), secret) };
  } catch (error) {
    const failure = bcsFailure(error);
    if (failure) return { ok: false, failure };
    throw error;
  }
}

function bcsFailure(error: unknown): BcsFailure | null {
  if (!(error instanceof ConvexError)) return null;
  const data = error.data as Partial<BcsFailure> | undefined;
  return data && typeof data.kind === "string" && typeof data.message === "string"
    ? (data as BcsFailure)
    : null;
}

export const BCS_STATUSES = [
  "draft",
  "proposed",
  "pending",
  "accepted",
  "implemented",
  "rejected",
  "superseded",
] as const;
export type BcsStatus = (typeof BCS_STATUSES)[number];

/**
 * A proposal page's address on the site: the main page, or a sub-page by slug, at a version, and
 * optionally with a comment thread open.
 */
export function bcsPagePath(number: number, slug: string, version?: number, comment?: string): string {
  const query = new URLSearchParams();
  if (slug) query.set("page", slug);
  if (version !== undefined) query.set("v", String(version));
  if (comment) query.set("comment", comment);
  const search = query.toString();
  return `/bcs/${number}${search ? `?${search}` : ""}`;
}

export function bcsId(number: number): string {
  return `BCS-${String(number).padStart(3, "0")}`;
}
