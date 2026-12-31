import { query, mutation } from "./_generated/server";
import { v } from "convex/values";
import { requireServerSecret } from "./serverSecret";

const PRESENCE_TIMEOUT = 30000;

export const getViewers = query({
  args: { bepId: v.id("beps") },
  handler: async (ctx, args) => {
    const cutoff = Date.now() - PRESENCE_TIMEOUT;

    const presenceRecords = await ctx.db
      .query("presence")
      .withIndex("by_bep", (q) => q.eq("bepId", args.bepId))
      .collect();

    const activeRecords = presenceRecords.filter((p) => p.lastSeen > cutoff);

    const viewers = await Promise.all(
      activeRecords.map(async (p) => {
        const user = await ctx.db.get(p.userId);
        return user
          ? {
              userId: p.userId,
              name: user.name,
              avatarUrl: user.avatarUrl,
            }
          : null;
      })
    );

    return viewers.filter((v) => v !== null);
  },
});

export const heartbeat = mutation({
  args: {
    secret: v.string(),
    bepId: v.id("beps"),
    userId: v.id("users"),
  },
  handler: async (ctx, args) => {
    requireServerSecret(args.secret);
    const now = Date.now();

    const existing = await ctx.db
      .query("presence")
      .withIndex("by_user_bep", (q) =>
        q.eq("userId", args.userId).eq("bepId", args.bepId)
      )
      .unique();

    if (existing) {
      await ctx.db.patch(existing._id, { lastSeen: now });
    } else {
      await ctx.db.insert("presence", {
        bepId: args.bepId,
        userId: args.userId,
        lastSeen: now,
      });
    }
  },
});

export const leave = mutation({
  args: {
    secret: v.string(),
    bepId: v.id("beps"),
    userId: v.id("users"),
  },
  handler: async (ctx, args) => {
    requireServerSecret(args.secret);
    const existing = await ctx.db
      .query("presence")
      .withIndex("by_user_bep", (q) =>
        q.eq("userId", args.userId).eq("bepId", args.bepId)
      )
      .unique();

    if (existing) {
      await ctx.db.delete(existing._id);
    }
  },
});
