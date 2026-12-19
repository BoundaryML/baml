import { mutation, query } from './_generated/server';
import { v } from 'convex/values';

const MAX_NAME = 80;
const MAX_EMAIL = 200;
const MAX_DESC = 280;

const RATE_WINDOW_MS = 60 * 60 * 1000;
const RATE_MAX_PER_WINDOW = 5;
const COOLDOWN_MS = 20 * 1000;

function clean(input: string): string {
  return input
    // eslint-disable-next-line no-control-regex
    .replace(/[\x00-\x1F\x7F]/g, ' ')
    .replace(/<[^>]*>/g, '')
    .replace(/\s+/g, ' ')
    .trim();
}

export const submit = mutation({
  args: {
    name: v.string(),
    email: v.string(),
    description: v.string(),
    website: v.optional(v.string()),
  },
  handler: async (ctx, args) => {
    if (args.website && args.website.length > 0) return;

    const name = clean(args.name).slice(0, MAX_NAME);
    const email = clean(args.email).toLowerCase();
    const description = clean(args.description).slice(0, MAX_DESC);

    if (!name || !email || !description) {
      throw new Error('Name, email, and description are all required.');
    }
    if (email.length > MAX_EMAIL) {
      throw new Error('Please enter a shorter email.');
    }
    if (!email.includes('@')) {
      throw new Error('Please enter a valid email.');
    }

    const now = Date.now();
    const priorByEmail = await ctx.db
      .query('slopPledges')
      .withIndex('by_email', (q) => q.eq('email', email))
      .collect();

    const recent = priorByEmail.filter((r) => now - r.createdAt < RATE_WINDOW_MS);
    if (recent.length >= RATE_MAX_PER_WINDOW) {
      throw new Error("You've pledged a few times already — please try again later.");
    }
    const lastAt = priorByEmail.reduce((max, r) => Math.max(max, r.createdAt), 0);
    if (now - lastAt < COOLDOWN_MS) {
      throw new Error('Hang on a moment before pledging again.');
    }
    if (priorByEmail.some((r) => r.description.toLowerCase() === description.toLowerCase())) {
      throw new Error('Looks like you already shared that one.');
    }

    await ctx.db.insert('slopPledges', {
      name,
      email,
      description,
      createdAt: now,
      approved: 0,
    });
  },
});

export const list = query({
  args: {},
  handler: async (ctx) => {
    const rows = await ctx.db
      .query('slopPledges')
      .withIndex('by_approved', (q) => q.eq('approved', 1))
      .order('desc')
      .take(100);
    return rows.map((r) => ({
      id: r._id,
      name: r.name,
      description: r.description,
      createdAt: r.createdAt,
    }));
  },
});
