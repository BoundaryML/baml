import { internalMutation } from "./_generated/server";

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

export const migrateToContentModel = internalMutation({
  args: {},
  handler: async (ctx) => {
    const results = {
      bepsMigrated: 0,
      bepVersionsMigrated: 0,
      errors: [] as string[],
    };

    const beps = await ctx.db.query("beps").collect();

    for (const bep of beps) {
      try {
        if ("content" in bep && typeof bep.content === "string") {
          continue;
        }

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

        await ctx.db.patch(bep._id, {
          content,
        });

        results.bepsMigrated++;
      } catch (error) {
        results.errors.push(`BEP ${bep._id}: ${String(error)}`);
      }
    }

    const versions = await ctx.db.query("bepVersions").collect();

    for (const version of versions) {
      try {
        if ("content" in version && typeof version.content === "string") {
          continue;
        }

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

        await ctx.db.patch(version._id, {
          content,
        });

        results.bepVersionsMigrated++;
      } catch (error) {
        results.errors.push(`BEPVersion ${version._id}: ${String(error)}`);
      }
    }

    const comments = await ctx.db.query("comments").collect();

    let commentsMigrated = 0;
    for (const comment of comments) {
      try {
        const oldComment = comment as unknown as {
          _id: typeof comment._id;
          sectionId?: string;
          sectionSlug?: string;
        };

        if (oldComment.sectionId || oldComment.sectionSlug) {
          await ctx.db.patch(comment._id, {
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

export const migrateCommentsToVersions = internalMutation({
  args: {},
  handler: async (ctx) => {
    const results = {
      commentsMigrated: 0,
      commentsSkipped: 0,
      errors: [] as string[],
    };

    const comments = await ctx.db.query("comments").collect();

    const commentsByBep = new Map<string, typeof comments>();
    for (const comment of comments) {
      const bepIdStr = comment.bepId.toString();
      if (!commentsByBep.has(bepIdStr)) {
        commentsByBep.set(bepIdStr, []);
      }
      commentsByBep.get(bepIdStr)!.push(comment);
    }

    for (const [bepIdStr, bepComments] of commentsByBep) {
      try {
        const sampleComment = bepComments[0];
        if (!sampleComment) continue;

        const latestVersion = await ctx.db
          .query("bepVersions")
          .withIndex("by_bep", (q) => q.eq("bepId", sampleComment.bepId))
          .order("desc")
          .first();

        if (!latestVersion) {
          results.errors.push(`BEP ${bepIdStr}: No versions found`);
          continue;
        }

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
