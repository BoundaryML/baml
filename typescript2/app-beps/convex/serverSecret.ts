import { ConvexError } from "convex/values";

export function requireServerSecret(given: string) {
  const expected = process.env.BCS_CONVEX_SECRET?.trim();
  if (!expected || expected.length < 32) {
    throw new ConvexError({
      kind: "not_configured",
      message: "BCS_CONVEX_SECRET is not set in Convex (32 characters or more).",
    });
  }
  const secret = given.trim();
  let difference = secret.length === expected.length ? 0 : 1;
  for (let i = 0; i < expected.length; i++) {
    difference |= expected.charCodeAt(i) ^ (i < secret.length ? secret.charCodeAt(i) : 0);
  }
  if (difference !== 0) {
    throw new ConvexError({
      kind: "not_configured",
      message: "BCS_CONVEX_SECRET differs between the site and Convex.",
    });
  }
}
