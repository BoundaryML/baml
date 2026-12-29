import { v } from "convex/values";
import { internalMutation } from "./_generated/server";

/**
 * Migration: User Roles to New Format
 *
 * This migration converts legacy roles to the new role format:
 *   - admin → bdfl
 *   - shepherd → team
 *   - member → unset
 *
 * Run this migration ONCE after deploying the schema changes:
 *   npx convex run migrations:migrateUserRoles
 */
export const migrateUserRoles = internalMutation({
  args: {},
  handler: async (ctx) => {
    const results = {
      adminToBdfl: 0,
      shepherdToTeam: 0,
      memberToUnset: 0,
      unchanged: 0,
      errors: [] as string[],
    };

    const users = await ctx.db.query("users").collect();

    for (const user of users) {
      try {
        const role = user.role as string;

        if (role === "admin") {
          await ctx.db.patch(user._id, { role: "bdfl" });
          results.adminToBdfl++;
        } else if (role === "shepherd") {
          await ctx.db.patch(user._id, { role: "team" });
          results.shepherdToTeam++;
        } else if (role === "member") {
          await ctx.db.patch(user._id, { role: "unset" });
          results.memberToUnset++;
        } else {
          results.unchanged++;
        }
      } catch (error) {
        results.errors.push(`User ${user._id}: ${String(error)}`);
      }
    }

    return {
      ...results,
      message: `Migration complete. Converted ${results.adminToBdfl} admin→bdfl, ${results.shepherdToTeam} shepherd→team, ${results.memberToUnset} member→unset. ${results.unchanged} users unchanged.`,
    };
  },
});

/**
 * Migration: Content Model Refactor (Phase 9)
 *
 * This migration updates existing data from the old 4-field section model
 * (summary, motivation, proposal, alternatives) to the new single `content` field model.
 *
 * Run this migration ONCE after deploying the schema changes:
 *   npx convex run migrations:migrateToContentModel
 */
export const migrateToContentModel = internalMutation({
  args: {},
  handler: async (ctx) => {
    const results = {
      bepsMigrated: 0,
      bepVersionsMigrated: 0,
      errors: [] as string[],
    };

    // Migrate BEPs
    const beps = await ctx.db.query("beps").collect();

    for (const bep of beps) {
      try {
        // Check if already migrated (has content field)
        if ("content" in bep && typeof bep.content === "string") {
          continue;
        }

        // Build content from old fields
        const oldBep = bep as unknown as {
          _id: typeof bep._id;
          summary?: string;
          motivation?: string;
          proposal?: string;
          alternatives?: string;
        };

        const sections: string[] = [];

        if (oldBep.summary) {
          sections.push(`## Summary\n\n${oldBep.summary}`);
        }
        if (oldBep.motivation) {
          sections.push(`## Motivation\n\n${oldBep.motivation}`);
        }
        if (oldBep.proposal) {
          sections.push(`## Proposal\n\n${oldBep.proposal}`);
        }
        if (oldBep.alternatives) {
          sections.push(`## Alternatives\n\n${oldBep.alternatives}`);
        }

        const content = sections.join("\n\n");

        // Update the BEP with the new content field
        await ctx.db.patch(bep._id, {
          content,
          // Remove old fields by setting them to undefined (Convex will delete them)
        });

        results.bepsMigrated++;
      } catch (error) {
        results.errors.push(`BEP ${bep._id}: ${String(error)}`);
      }
    }

    // Migrate BEP Versions
    const versions = await ctx.db.query("bepVersions").collect();

    for (const version of versions) {
      try {
        // Check if already migrated
        if ("content" in version && typeof version.content === "string") {
          continue;
        }

        // Build content from old fields
        const oldVersion = version as unknown as {
          _id: typeof version._id;
          summary?: string;
          motivation?: string;
          proposal?: string;
          alternatives?: string;
        };

        const sections: string[] = [];

        if (oldVersion.summary) {
          sections.push(`## Summary\n\n${oldVersion.summary}`);
        }
        if (oldVersion.motivation) {
          sections.push(`## Motivation\n\n${oldVersion.motivation}`);
        }
        if (oldVersion.proposal) {
          sections.push(`## Proposal\n\n${oldVersion.proposal}`);
        }
        if (oldVersion.alternatives) {
          sections.push(`## Alternatives\n\n${oldVersion.alternatives}`);
        }

        const content = sections.join("\n\n");

        // Update the version with the new content field
        await ctx.db.patch(version._id, {
          content,
        });

        results.bepVersionsMigrated++;
      } catch (error) {
        results.errors.push(`BEPVersion ${version._id}: ${String(error)}`);
      }
    }

    // Migrate comments from sectionId/sectionSlug to pageId
    // Since we're removing sections entirely, existing section comments
    // will be associated with the main content (pageId = undefined)
    const comments = await ctx.db.query("comments").collect();

    let commentsMigrated = 0;
    for (const comment of comments) {
      try {
        const oldComment = comment as unknown as {
          _id: typeof comment._id;
          sectionId?: string;
          sectionSlug?: string;
        };

        // If comment has old sectionId/sectionSlug fields, clear them
        // The pageId field will default to undefined (main content)
        if (oldComment.sectionId || oldComment.sectionSlug) {
          await ctx.db.patch(comment._id, {
            // pageId will be undefined, associating with main content
          });
          commentsMigrated++;
        }
      } catch (error) {
        results.errors.push(`Comment ${comment._id}: ${String(error)}`);
      }
    }

    return {
      ...results,
      commentsMigrated,
      message: `Migration complete. Migrated ${results.bepsMigrated} BEPs, ${results.bepVersionsMigrated} versions, ${commentsMigrated} comments.`,
    };
  },
});

/**
 * Migration: Assign Version IDs to Comments (Phase 10)
 *
 * This migration assigns existing comments to their BEP's latest version.
 * Comments without a versionId will be assigned to the current (latest) version.
 *
 * Run this migration ONCE after deploying the schema changes:
 *   npx convex run migrations:migrateCommentsToVersions
 */
export const migrateCommentsToVersions = internalMutation({
  args: {},
  handler: async (ctx) => {
    const results = {
      commentsMigrated: 0,
      commentsSkipped: 0,
      errors: [] as string[],
    };

    // Get all comments
    const comments = await ctx.db.query("comments").collect();

    // Group comments by bepId for efficiency
    const commentsByBep = new Map<string, typeof comments>();
    for (const comment of comments) {
      const bepIdStr = comment.bepId.toString();
      if (!commentsByBep.has(bepIdStr)) {
        commentsByBep.set(bepIdStr, []);
      }
      commentsByBep.get(bepIdStr)!.push(comment);
    }

    // For each BEP, get the latest version and assign it to comments without versionId
    for (const [bepIdStr, bepComments] of commentsByBep) {
      try {
        // Get the first comment to extract the actual bepId
        const sampleComment = bepComments[0];
        if (!sampleComment) continue;

        // Get the latest version for this BEP
        const latestVersion = await ctx.db
          .query("bepVersions")
          .withIndex("by_bep", (q) => q.eq("bepId", sampleComment.bepId))
          .order("desc")
          .first();

        if (!latestVersion) {
          results.errors.push(`BEP ${bepIdStr}: No versions found`);
          continue;
        }

        // Update all comments for this BEP that don't have a versionId
        for (const comment of bepComments) {
          if (comment.versionId) {
            results.commentsSkipped++;
            continue;
          }

          await ctx.db.patch(comment._id, {
            versionId: latestVersion._id,
          });
          results.commentsMigrated++;
        }
      } catch (error) {
        results.errors.push(`BEP ${bepIdStr}: ${String(error)}`);
      }
    }

    return {
      ...results,
      message: `Migration complete. Migrated ${results.commentsMigrated} comments, skipped ${results.commentsSkipped} (already had versionId).`,
    };
  },
});

/** The BEPs posted without signing in on 2026-12-26, before writes needed a collaborator. */
const SPAM_BEPS: ReadonlyArray<{ number: number; titlePrefix: string }> = [
  { number: 9999, titlePrefix: "unauth-write-test" },
  { number: 10001, titlePrefix: "probe-slack-test" },
  { number: 10002, titlePrefix: "OOB-Slack-Probe " },
  { number: 10003, titlePrefix: "judge-unauth-poc" },
  { number: 10004, titlePrefix: "judge-timing-0" },
  { number: 10005, titlePrefix: "judge-timing-1" },
  { number: 10006, titlePrefix: "judge-timing-2" },
];

/** Every table whose rows belong to one BEP. */
const BEP_CHILD_TABLES = [
  "bepVersions",
  "bepPages",
  "comments",
  "decisions",
  "openIssues",
  "presence",
  "versionAnalysisJobs",
  "userStances",
  "summaries",
] as const;

/**
 * Migration: Remove the Spam BEPs and Renumber the Real Ones After Them
 *
 * New BEPs take the highest number plus one, so spam numbered 9999 and up pushed real BEPs past
 * 10000. This deletes the spam with everything attached to it, then gives each real BEP numbered
 * above 9999 the next free number, in order.
 *
 * It only reports what it would do unless `apply` is true. Take a backup first:
 *   npx convex export --prod --path <file>.zip
 *   npx convex run --prod migrations:removeSpamBepsAndRenumber
 *   npx convex run --prod migrations:removeSpamBepsAndRenumber '{"apply": true}'
 */
export const removeSpamBepsAndRenumber = internalMutation({
  args: { apply: v.optional(v.boolean()) },
  handler: async (ctx, args) => {
    const apply = args.apply ?? false;
    const beps = await ctx.db.query("beps").withIndex("by_number").collect();

    // A number alone is not enough to delete by: after a run, real BEPs could reach it again.
    const spam = beps.filter((bep) =>
      SPAM_BEPS.some((each) => each.number === bep.number && bep.title.startsWith(each.titlePrefix))
    );
    const spamIds = new Set(spam.map((bep) => bep._id));
    const real = beps.filter((bep) => !spamIds.has(bep._id));

    const pointingAtSpam = real.filter((bep) => bep.supersededBy && spamIds.has(bep.supersededBy));
    if (pointingAtSpam.length > 0) {
      throw new Error(
        `Superseded by a spam BEP: ${pointingAtSpam.map((bep) => bep.number).join(", ")}`
      );
    }

    const deleted = [];
    for (const bep of spam) {
      const attached: Record<string, number> = {};
      for (const table of BEP_CHILD_TABLES) {
        const rows = await ctx.db
          .query(table)
          .withIndex("by_bep", (q) => q.eq("bepId", bep._id))
          .collect();
        if (rows.length > 0) attached[table] = rows.length;
        if (apply) for (const row of rows) await ctx.db.delete(row._id);
      }
      if (apply) await ctx.db.delete(bep._id);
      deleted.push({ number: bep.number, title: bep.title, attached });
    }

    let next = Math.max(0, ...real.filter((bep) => bep.number < 9999).map((bep) => bep.number)) + 1;
    const renumbered = [];
    for (const bep of real.filter((each) => each.number >= 9999)) {
      if (apply) await ctx.db.patch(bep._id, { number: next });
      renumbered.push({ from: bep.number, to: next, title: bep.title });
      next += 1;
    }

    return { applied: apply, deleted, renumbered, nextNumber: next };
  },
});
