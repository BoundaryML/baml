"use client";

import { useCallback } from "react";
import {
  getFunctionName,
  type FunctionArgs,
  type FunctionReference,
  type FunctionReturnType,
} from "convex/server";

/**
 * Convex's useMutation, for BEPs: the write goes through the site's server, which checks who is
 * signed in, since Convex refuses writes from the browser. The mutation must be listed in
 * src/lib/bep-writes.ts.
 */
export function useBepMutation<M extends FunctionReference<"mutation">>(mutation: M) {
  const name = getFunctionName(mutation);
  return useCallback(
    async (args: Omit<FunctionArgs<M>, "secret">): Promise<FunctionReturnType<M>> => {
      const response = await fetch("/api/beps/write", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ name, args }),
      });
      const body = await response.json().catch(() => null);
      if (!response.ok || !body) throw new Error(body?.error ?? "Could not save. Try again.");
      return body.value;
    },
    [name]
  );
}
