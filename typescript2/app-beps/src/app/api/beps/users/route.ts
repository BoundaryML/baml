import { api } from "../../../../../convex/_generated/api";
import { bcsCall } from "@/lib/bcs-convex";
import { currentBepUser, json, refused } from "@/lib/beps-session";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/** Everyone, with emails and roles, for the user management page. Team and BDFL only. */
export async function GET() {
  const user = await currentBepUser();
  if (!user.ok) return refused(user);
  const users = await bcsCall((convex, secret) =>
    convex.query(api.users.listForManagement, { secret, requesterId: user.value._id })
  );
  return users.ok ? json({ users: users.value }) : refused(users);
}
