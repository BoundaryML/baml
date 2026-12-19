import { createHmac, timingSafeEqual } from "node:crypto";
import { cookies } from "next/headers";

export const BCS_COOKIE = "bcs_session";
const ACCESS_SECONDS = 14 * 24 * 60 * 60;
type Use = "session" | "cli";
const TOKEN_PREFIX = "bcs_";

export const BCS_ORG = "BoundaryML";

export type BcsViewer = { githubId: string; login: string; via: "org"; checkedAt: number };

export function accessEndsAt(viewer: BcsViewer): number {
  return viewer.checkedAt + ACCESS_SECONDS;
}

export async function isBcsOrgMember(accessToken: string): Promise<boolean> {
  try {
    const response = await fetch(`https://api.github.com/user/memberships/orgs/${BCS_ORG}`, {
      headers: { Authorization: `Bearer ${accessToken}`, Accept: "application/vnd.github+json" },
      cache: "no-store",
      signal: AbortSignal.timeout(5_000),
    });
    if (response.status === 403) {
      const why = await response.json().catch(() => ({}));
      console.warn(`GitHub refused the ${BCS_ORG} membership check:`, why?.message);
    }
    if (!response.ok) return false;
    const membership = (await response.json()) as { state?: string };
    return membership.state === "active";
  } catch (error) {
    console.warn(`The ${BCS_ORG} membership check failed:`, error);
    return false;
  }
}

function secret(): string | null {
  const value = process.env.BCS_SESSION_SECRET?.trim();
  return value && value.length >= 32 ? value : null;
}

export function bcsSessionConfigured(): boolean {
  return secret() !== null;
}

function mac(payload: string, key: string): string {
  return createHmac("sha256", key).update(payload).digest("base64url");
}

function sign(viewer: BcsViewer, use: Use): string | null {
  const key = secret();
  if (!key) return null;
  const payload = Buffer.from(
    JSON.stringify({ ...viewer, use, exp: accessEndsAt(viewer) })
  ).toString("base64url");
  return `${payload}.${mac(payload, key)}`;
}

export function signSession(viewer: BcsViewer): string | null {
  return sign(viewer, "session");
}

export function signCliToken(viewer: BcsViewer): string | null {
  const signed = sign(viewer, "cli");
  return signed && `${TOKEN_PREFIX}${signed}`;
}

export function verifySession(token: string | undefined): BcsViewer | null {
  return verify(token, "session");
}

export function verifyCliRequest(headers: Headers): BcsViewer | null {
  const bearer = headers.get("authorization")?.match(/^Bearer (.+)$/)?.[1];
  if (!bearer?.startsWith(TOKEN_PREFIX)) return null;
  return verify(bearer.slice(TOKEN_PREFIX.length), "cli");
}

function verify(token: string | undefined, use: Use): BcsViewer | null {
  const key = secret();
  if (!key || !token) return null;
  const [payload, signature] = token.split(".");
  if (!payload || !signature) return null;
  const expected = Buffer.from(mac(payload, key));
  const given = Buffer.from(signature);
  if (expected.length !== given.length || !timingSafeEqual(expected, given)) return null;
  try {
    const claims = JSON.parse(Buffer.from(payload, "base64url").toString("utf8"));
    const now = Date.now() / 1000;
    if (claims.use !== use) return null;
    if (typeof claims.githubId !== "string" || typeof claims.login !== "string") return null;
    if (claims.via !== "org" || typeof claims.checkedAt !== "number") return null;
    const viewer: BcsViewer = {
      githubId: claims.githubId,
      login: claims.login,
      via: "org",
      checkedAt: claims.checkedAt,
    };
    if (typeof claims.exp !== "number" || claims.exp < now) return null;
    if (accessEndsAt(viewer) < now || claims.exp > accessEndsAt(viewer)) return null;
    return viewer;
  } catch {
    return null;
  }
}

export const sessionCookie = {
  httpOnly: true,
  secure: process.env.NODE_ENV === "production",
  sameSite: "lax" as const,
  path: "/",
  maxAge: ACCESS_SECONDS,
};

export async function currentViewer(): Promise<BcsViewer | null> {
  if (process.env.NODE_ENV !== "production" && process.env.BCS_DEV_VIEWER) {
    return {
      githubId: process.env.BCS_DEV_GITHUB_ID ?? "dev",
      login: process.env.BCS_DEV_VIEWER,
      via: "org",
      checkedAt: Math.floor(Date.now() / 1000),
    };
  }
  const jar = await cookies();
  return verifySession(jar.get(BCS_COOKIE)?.value);
}
