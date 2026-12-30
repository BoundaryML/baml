// The signed-in collaborator's user record, for the BEP routes. Server only.
import { NextResponse } from "next/server";
import { api } from "../../convex/_generated/api";
import { bcsCall, type BcsFailure, type BcsResult } from "./bcs-convex";
import { currentCollaborator } from "./beps-user";

const SIGN_IN: BcsFailure = {
  kind: "forbidden",
  message: "Sign in with GitHub as a BoundaryML member or invited collaborator.",
};

/** The Convex user of the collaborator making this request. */
export async function currentBepUser() {
  const account = await currentCollaborator();
  if (!account) return { ok: false as const, failure: SIGN_IN };
  const found = await bcsCall((convex, secret) =>
    convex.query(api.users.byGitHubId, { secret, githubId: account.githubId })
  );
  if (!found.ok) return found;
  if (found.value) return { ok: true as const, value: found.value };
  // Production records every sign-in in the GitHub callback; BCS_DEV_VIEWER has no sign-in.
  if (process.env.NODE_ENV !== "production") {
    return bcsCall(async (convex, secret) => {
      const { githubId, login } = account;
      await convex.mutation(api.users.recordGitHubSignIn, { secret, githubId, name: login });
      return (await convex.query(api.users.byGitHubId, { secret, githubId }))!;
    });
  }
  return { ok: false as const, failure: SIGN_IN };
}

export function json(body: unknown, status = 200) {
  return NextResponse.json(body, { status, headers: { "Cache-Control": "no-store" } });
}

export function refused({ failure }: Extract<BcsResult<never>, { ok: false }>) {
  const status =
    failure.kind === "forbidden" ? 403 : failure.kind === "not_configured" ? 503 : 400;
  return json({ error: failure.message }, status);
}

/** The body, only when sent as JSON: another site's page cannot do that without CORS approval. */
export async function jsonBody(request: Request): Promise<Record<string, unknown> | null> {
  if (!request.headers.get("content-type")?.startsWith("application/json")) return null;
  const body = await request.json().catch(() => null);
  return body && typeof body === "object" && !Array.isArray(body) ? body : null;
}
