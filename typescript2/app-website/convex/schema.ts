import { defineSchema, defineTable } from 'convex/server';
import { v } from 'convex/values';

export default defineSchema({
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
    name: v.string(),
    email: v.string(),
    description: v.string(),
    createdAt: v.number(),
    approved: v.optional(v.number()),
  })
    .index('by_created', ['createdAt'])
    .index('by_email', ['email'])
    .index('by_approved', ['approved', 'createdAt']),

  bamlcodeFeedback: defineTable({
    feedback: v.string(),
    name: v.optional(v.string()),
    email: v.optional(v.string()),
    slug: v.optional(v.string()),
    createdAt: v.number(),
  }).index('by_created', ['createdAt']),
});
