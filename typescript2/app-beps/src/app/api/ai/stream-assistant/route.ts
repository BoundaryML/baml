// The AI assistant, for collaborators: each call spends Anthropic credits. Convex answers only
// requests with the server secret, and its stream is passed through.
import { serverSecret } from "@/lib/bcs-convex";
import { currentBepUser, json, jsonBody, refused } from "@/lib/beps-session";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";
export const maxDuration = 300;

export async function POST(request: Request) {
  const user = await currentBepUser();
  if (!user.ok) return refused(user);
  const body = await jsonBody(request);
  if (!body) return json({ error: "Expected a JSON body." }, 400);

  // Convex serves HTTP actions beside the deployment: .convex.site, or the next port locally.
  const site =
    process.env.CONVEX_SITE_URL ??
    process.env.NEXT_PUBLIC_CONVEX_URL!.replace(".convex.cloud", ".convex.site");
  const response = await fetch(`${site}/api/ai/stream-assistant`, {
    method: "POST",
    headers: { "Content-Type": "application/json", "X-Beps-Server-Secret": serverSecret() },
    body: JSON.stringify(body),
    signal: request.signal,
    cache: "no-store",
  });
  return new Response(response.body, {
    status: response.status,
    headers: {
      "Content-Type": response.headers.get("Content-Type") ?? "text/plain; charset=utf-8",
      "Cache-Control": "no-store",
    },
  });
}
