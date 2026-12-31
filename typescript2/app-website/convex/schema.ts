import { defineSchema, defineTable } from 'convex/server';
import { v } from 'convex/values';

export default defineSchema({
  // /bamlcode feedback — one row per submission from the solve page. Only
  // `feedback` is required; name/email are optional. `slug` records which
  // problem the user was on (helpful for triaging). See convex/bamlcodeFeedback.ts.
  bamlcodeFeedback: defineTable({
    createdAt: v.number(),
    email: v.optional(v.string()),
    feedback: v.string(),
    name: v.optional(v.string()),
    slug: v.optional(v.string()),
  }).index('by_created', ['createdAt']),
  // Sheep Council registry — one row per form submission.
  // The loops*/discordRole* fields track the two onboarding side-effects of an
  // insert (Loops contact + welcome event, and the Discord role). All optional:
  // a row exists from the moment of insert, before either side-effect runs.
  councilSubmissions: defineTable({
    address: v.string(),
    createdAt: v.number(),
    discord: v.string(),
    // Discord role assignment (see convex/discord.ts).
    discordRoleAttempts: v.optional(v.number()),
    discordRoleError: v.optional(v.string()),
    discordRoleSyncedAt: v.optional(v.number()),
    discordUserId: v.optional(v.string()),
    email: v.string(),
    // Optional: legacy rows predate these fields. New submissions always send
    // them (the form requires them; `submit` validates).
    firstName: v.optional(v.string()),
    lastName: v.optional(v.string()),
    // Loops onboarding (see convex/loops.ts).
    loopsAttempts: v.optional(v.number()),
    loopsContactId: v.optional(v.string()),
    loopsError: v.optional(v.string()),
    loopsSyncedAt: v.optional(v.number()),
  }).index('by_discord_role_sync', ['discordRoleSyncedAt']),

  // War-on-slop pledges: how someone fights slop with slop (see
  // convex/slopPledges.ts and app/fight-slop-with-slop).
  slopPledges: defineTable({
    // Moderation gate: undefined/0 = pending review, 1 = approved & shown on the
    // site. Flip to 1 manually in the Convex dashboard to publish a pledge.
    approved: v.optional(v.number()),
    createdAt: v.number(),
    description: v.string(),
    email: v.string(), // collected, never exposed publicly
    name: v.string(),
  })
    .index('by_created', ['createdAt'])
    .index('by_email', ['email'])
    .index('by_approved', ['approved', 'createdAt']),
});
