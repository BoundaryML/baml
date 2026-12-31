import { defineSchema, defineTable } from 'convex/server';
import { v } from 'convex/values';

export default defineSchema({
  bamlcodeFeedback: defineTable({
    createdAt: v.number(),
    email: v.optional(v.string()),
    feedback: v.string(),
    name: v.optional(v.string()),
    slug: v.optional(v.string()),
  }).index('by_created', ['createdAt']),
  councilSubmissions: defineTable({
    address: v.string(),
    createdAt: v.number(),
    discord: v.string(),
    discordRoleAttempts: v.optional(v.number()),
    discordRoleError: v.optional(v.string()),
    discordRoleSyncedAt: v.optional(v.number()),
    discordUserId: v.optional(v.string()),
    email: v.string(),
    firstName: v.optional(v.string()),
    lastName: v.optional(v.string()),
    loopsAttempts: v.optional(v.number()),
    loopsContactId: v.optional(v.string()),
    loopsError: v.optional(v.string()),
    loopsSyncedAt: v.optional(v.number()),
  }).index('by_discord_role_sync', ['discordRoleSyncedAt']),

  slopPledges: defineTable({
    // Moderation gate: undefined/0 = pending review, 1 = approved & shown on the
    // site. Flip to 1 manually in the Convex dashboard to publish a pledge.
    approved: v.optional(v.number()),
    createdAt: v.number(),
    description: v.string(),
    email: v.string(),
    name: v.string(),
  })
    .index('by_created', ['createdAt'])
    .index('by_email', ['email'])
    .index('by_approved', ['approved', 'createdAt']),
});
