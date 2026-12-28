// Every BEP write the browser makes: checks who is signed in, then calls Convex as them.
import { BEP_WRITES } from "@/lib/bep-writes";
import { bcsCall } from "@/lib/bcs-convex";
import { currentBepUser, json, jsonBody, refused } from "@/lib/beps-session";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function POST(request: Request) {
  const user = await currentBepUser();
  if (!user.ok) return refused(user);

  const body = await jsonBody(request);
  const write = typeof body?.name === "string" ? BEP_WRITES.get(body.name) : undefined;
  if (!write || !body?.args || typeof body.args !== "object") {
    return json({ error: "Unknown write." }, 400);
  }
  try {
    const result = await bcsCall((convex, secret) =>
      convex.mutation(write.mutation, {
        ...(body.args as object),
        ...(write.actor ? { [write.actor]: user.value._id } : {}),
        secret,
      })
    );
    return result.ok ? json({ value: result.value ?? null }) : refused(result);
  } catch (error) {
    console.error(`${body.name} failed:`, error);
    return json({ error: "Could not save. Try again." }, 500);
  }
}
