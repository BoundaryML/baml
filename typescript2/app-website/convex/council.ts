import { v } from 'convex/values';

import { query } from './_generated/server';
import { mutation } from './triggers';

export const checkPassword = query({
  args: { password: v.string() },
  handler: async (_ctx, { password }) => {
    const expected = process.env.SHEEP_COUNCIL_PASSWORD;
    return (
      !!expected &&
      password.trim().toLowerCase() === expected.trim().toLowerCase()
    );
  },
});

export const submit = mutation({
  args: {
    address: v.string(),
    discord: v.string(),
    email: v.string(),
    firstName: v.optional(v.string()),
    lastName: v.optional(v.string()),
  },
  handler: async (ctx, args) => {
    await ctx.db.insert('councilSubmissions', {
      address: args.address.trim(),
      createdAt: Date.now(),
      discord: args.discord.trim(),
      email: args.email.trim(),
      firstName: args.firstName?.trim(),
      lastName: args.lastName?.trim(),
    });
  },
});
