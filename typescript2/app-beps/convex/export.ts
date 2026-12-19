import { query } from "./_generated/server";
import { v } from "convex/values";
import { Id } from "./_generated/dataModel";

export const getAllBepsForExport = query({
  args: {},
  handler: async (ctx) => {
    const beps = await ctx.db
      .query("beps")
      .withIndex("by_number")
      .collect();

    const enrichedBeps = await Promise.all(
      beps.map(async (bep) => {
        const [pages, shepherds, versions, openIssueCount] = await Promise.all([
          ctx.db
            .query("bepPages")
            .withIndex("by_bep_order", (q) => q.eq("bepId", bep._id))
            .collect(),

          Promise.all(bep.shepherds.map((id) => ctx.db.get(id))),

          ctx.db
            .query("bepVersions")
            .withIndex("by_bep", (q) => q.eq("bepId", bep._id))
            .order("desc")
            .take(1),

          ctx.db
            .query("openIssues")
            .withIndex("by_bep_unresolved", (q) =>
              q.eq("bepId", bep._id).eq("resolved", false)
            )
            .collect()
            .then((issues) => issues.length),
        ]);

        return {
          _id: bep._id,
          number: bep.number,
          title: bep.title,
          status: bep.status,
          content: bep.content ?? "",
          shepherdNames: shepherds
            .filter((s) => s !== null)
            .map((s) => s!.name),
          currentVersion: versions[0]?.version ?? 1,
          openIssueCount,
          createdAt: bep.createdAt,
          updatedAt: bep.updatedAt,
          isGoodReference: bep.isGoodReference ?? false,
          pages: pages.map((p) => ({
            _id: p._id,
            slug: p.slug,
            title: p.title,
            content: p.content,
            order: p.order,
            parentSlug: p.parentSlug,
          })),
        };
      })
    );

    return {
      beps: enrichedBeps,
      exportedAt: Date.now(),
    };
  },
});

export const getFullBepForExport = query({
  args: { bepId: v.id("beps") },
  handler: async (ctx, args) => {
    const bep = await ctx.db.get(args.bepId);
    if (!bep) return null;

    const [
      pages,
      comments,
      decisions,
      issues,
      versions,
      shepherds,
      summaries,
    ] = await Promise.all([
      ctx.db
        .query("bepPages")
        .withIndex("by_bep_order", (q) => q.eq("bepId", args.bepId))
        .collect(),

      ctx.db
        .query("comments")
        .withIndex("by_bep", (q) => q.eq("bepId", args.bepId))
        .collect(),

      ctx.db
        .query("decisions")
        .withIndex("by_bep", (q) => q.eq("bepId", args.bepId))
        .collect(),

      ctx.db
        .query("openIssues")
        .withIndex("by_bep", (q) => q.eq("bepId", args.bepId))
        .collect(),

      ctx.db
        .query("bepVersions")
        .withIndex("by_bep", (q) => q.eq("bepId", args.bepId))
        .order("desc")
        .collect(),

      Promise.all(bep.shepherds.map((id) => ctx.db.get(id))),

      ctx.db
        .query("summaries")
        .withIndex("by_bep", (q) => q.eq("bepId", args.bepId))
        .collect(),
    ]);

    const userIds = new Set<Id<"users">>();

    for (const comment of comments) {
      userIds.add(comment.authorId);
      if (comment.resolvedBy) userIds.add(comment.resolvedBy);
    }

    for (const decision of decisions) {
      for (const participantId of decision.participants) {
        userIds.add(participantId);
      }
    }

    for (const issue of issues) {
      userIds.add(issue.raisedBy);
      if (issue.assignedTo) userIds.add(issue.assignedTo);
    }

    for (const version of versions) {
      userIds.add(version.editedBy);
    }

    for (const summary of summaries) {
      if (summary.reviewedBy) userIds.add(summary.reviewedBy);
    }

    const userIdArray = Array.from(userIds);
    const users = await Promise.all(
      userIdArray.map((id) => ctx.db.get(id))
    );

    const userMap: Record<string, { name: string; avatarUrl?: string }> = {};
    for (let i = 0; i < userIdArray.length; i++) {
      const user = users[i];
      if (user) {
        userMap[userIdArray[i]] = { name: user.name, avatarUrl: user.avatarUrl };
      }
    }

    const versionMap: Record<string, number> = {};
    for (const version of versions) {
      versionMap[version._id] = version.version;
    }

    const currentVersionNumber = versions.length > 0 ? versions[0].version : 1;

    const enrichedComments = comments.map((comment) => ({
      ...comment,
      authorName: userMap[comment.authorId]?.name ?? "Unknown",
      resolvedByName: comment.resolvedBy
        ? userMap[comment.resolvedBy]?.name
        : undefined,
      versionNumber: comment.versionId ? versionMap[comment.versionId] : undefined,
    }));

    const enrichedDecisions = decisions.map((decision) => ({
      ...decision,
      participantNames: decision.participants
        .map((id) => userMap[id]?.name ?? "Unknown")
        .filter(Boolean),
    }));

    const enrichedIssues = issues.map((issue) => ({
      ...issue,
      raisedByName: userMap[issue.raisedBy]?.name ?? "Unknown",
      assignedToName: issue.assignedTo
        ? userMap[issue.assignedTo]?.name
        : undefined,
    }));

    const enrichedVersions = versions.map((version) => ({
      ...version,
      editorName: userMap[version.editedBy]?.name ?? "Unknown",
    }));

    const enrichedSummaries = summaries.map((summary) => ({
      ...summary,
      reviewerName: summary.reviewedBy
        ? userMap[summary.reviewedBy]?.name
        : undefined,
    }));

    return {
      bep: {
        ...bep,
        shepherdNames: shepherds.filter((s) => s !== null).map((s) => s!.name),
      },
      pages,
      comments: enrichedComments,
      decisions: enrichedDecisions,
      issues: enrichedIssues,
      versions: enrichedVersions,
      summaries: enrichedSummaries,
      currentVersion: currentVersionNumber,
      exportedAt: Date.now(),
    };
  },
});
