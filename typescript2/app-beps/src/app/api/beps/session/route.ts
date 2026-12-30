import { currentBepUser, json, refused } from "@/lib/beps-session";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/** The signed-in collaborator, or null for everyone else, who can only read. */
export async function GET() {
  const user = await currentBepUser();
  if (user.ok) return json({ user: user.value });
  return user.failure.kind === "forbidden" ? json({ user: null }) : refused(user);
}
