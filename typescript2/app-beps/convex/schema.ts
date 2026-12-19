import { defineSchema, defineTable } from "convex/server";
import { v } from "convex/values";

export const bepStatus = v.union(
  v.literal("draft"),
  v.literal("proposed"),
  v.literal("pending"),
  v.literal("accepted"),
  v.literal("implemented"),
  v.literal("rejected"),
  v.literal("superseded")
);

export const userStance = v.union(
  v.literal("support"),
  v.literal("neutral"),
  v.literal("oppose")
);

export const commentType = v.union(
  v.literal("discussion"),
  v.literal("concern"),
  v.literal("question")
);

export const summaryStatus = v.union(
  v.literal("draft"),
  v.literal("approved"),
  v.literal("applied")
);

export const userRole = v.union(
  v.literal("bdfl"),
  v.literal("team"),
  v.literal("unset"),
  v.literal("admin"),
  v.literal("shepherd"),
  v.literal("member")
);

export const bcsPageFormat = v.union(v.literal("markdown"), v.literal("html"));

export const bcsPageOutline = v.object({
  slug: v.string(),
  title: v.string(),
  parentSlug: v.optional(v.string()),
  format: bcsPageFormat,
});

export default defineSchema({
  users: defineTable({
    name: v.string(),
    avatarUrl: v.optional(v.string()),
    githubId: v.optional(v.string()),
    role: userRole,
    createdAt: v.number(),
    isSpecialAccount: v.optional(v.boolean()),
    boundaryEmail: v.optional(v.string()),
    slackUserId: v.optional(v.string()),
    apiToken: v.optional(v.string()),
  })
    .index("by_name", ["name"])
    .index("by_github_id", ["githubId"])
    .index("by_api_token", ["apiToken"]),

  beps: defineTable({
    number: v.number(),
    title: v.string(),
    status: bepStatus,
    shepherds: v.array(v.id("users")),

    content: v.optional(v.string()),

    summary: v.optional(v.string()),
    motivation: v.optional(v.string()),
    proposal: v.optional(v.string()),
    alternatives: v.optional(v.string()),

    createdAt: v.number(),
    updatedAt: v.number(),
    supersededBy: v.optional(v.id("beps")),

    implementedBy: v.optional(v.array(v.id("users"))),

    slackThreadTs: v.optional(v.string()),

    isGoodReference: v.optional(v.boolean()),
  })
    .index("by_number", ["number"])
    .index("by_status", ["status"])
    .index("by_updatedAt", ["updatedAt"]),

  bepVersions: defineTable({
    bepId: v.id("beps"),
    version: v.number(),

    title: v.string(),
    content: v.optional(v.string()),

    pagesSnapshot: v.optional(v.array(v.object({
      slug: v.string(),
      title: v.string(),
      content: v.string(),
      order: v.number(),
      parentSlug: v.optional(v.string()),
    }))),

    summary: v.optional(v.string()),
    motivation: v.optional(v.string()),
    proposal: v.optional(v.string()),
    alternatives: v.optional(v.string()),

    editedBy: v.id("users"),
    editNote: v.optional(v.string()),
    createdAt: v.number(),
  })
    .index("by_bep", ["bepId"])
    .index("by_bep_version", ["bepId", "version"]),

  bepPages: defineTable({
    bepId: v.id("beps"),
    slug: v.string(),
    title: v.string(),
    content: v.string(),
    order: v.number(),
    parentSlug: v.optional(v.string()),
    createdAt: v.number(),
    updatedAt: v.number(),
  })
    .index("by_bep", ["bepId"])
    .index("by_bep_order", ["bepId", "order"])
    .index("by_bep_slug", ["bepId", "slug"]),

  comments: defineTable({
    bepId: v.id("beps"),
    versionId: v.optional(v.id("bepVersions")),
    pageId: v.optional(v.id("bepPages")),
    authorId: v.id("users"),
    parentId: v.optional(v.id("comments")),

    sectionId: v.optional(v.string()),
    sectionSlug: v.optional(v.string()),

    type: commentType,
    content: v.string(),

    anchor: v.optional(v.object({
      nodeId: v.string(),
      nodeType: v.string(),
      nodeText: v.string(),
    })),

    reactions: v.optional(v.object({
      thumbsUp: v.optional(v.array(v.id("users"))),
      thumbsDown: v.optional(v.array(v.id("users"))),
      heart: v.optional(v.array(v.id("users"))),
      thinking: v.optional(v.array(v.id("users"))),
    })),

    resolved: v.boolean(),
    resolvedBy: v.optional(v.id("users")),
    resolvedAt: v.optional(v.number()),

    createdAt: v.number(),
    updatedAt: v.number(),
  })
    .index("by_bep", ["bepId"])
    .index("by_bep_page", ["bepId", "pageId"])
    .index("by_version", ["versionId"])
    .index("by_bep_version", ["bepId", "versionId"])
    .index("by_parent", ["parentId"])
    .index("by_bep_unresolved", ["bepId", "resolved"]),

  decisions: defineTable({
    bepId: v.id("beps"),

    title: v.string(),
    description: v.string(),
    rationale: v.optional(v.string()),

    sourceCommentIds: v.array(v.id("comments")),

    participants: v.array(v.id("users")),

    decidedAt: v.number(),
    createdAt: v.number(),
  })
    .index("by_bep", ["bepId"])
    .index("by_decidedAt", ["decidedAt"]),

  openIssues: defineTable({
    bepId: v.id("beps"),

    title: v.string(),
    description: v.optional(v.string()),
    raisedBy: v.id("users"),
    assignedTo: v.optional(v.id("users")),

    sourceCommentId: v.optional(v.id("comments")),
    relatedCommentIds: v.optional(v.array(v.id("comments"))),

    resolved: v.boolean(),
    resolution: v.optional(v.string()),
    resolvedAt: v.optional(v.number()),

    createdAt: v.number(),
  })
    .index("by_bep", ["bepId"])
    .index("by_bep_unresolved", ["bepId", "resolved"])
    .index("by_assignee", ["assignedTo"]),

  presence: defineTable({
    bepId: v.id("beps"),
    userId: v.id("users"),
    lastSeen: v.number(),
  })
    .index("by_bep", ["bepId"])
    .index("by_user_bep", ["userId", "bepId"]),

  versionAnalysisJobs: defineTable({
    bepId: v.id("beps"),
    versionId: v.id("bepVersions"),
    previousVersionId: v.id("bepVersions"),

    status: v.union(
      v.literal("pending"),
      v.literal("analyzing"),
      v.literal("completed"),
      v.literal("failed")
    ),

    result: v.optional(v.object({
      addressedFeedback: v.array(v.object({
        feedbackId: v.string(),
        feedbackType: v.string(),
        originalContent: v.string(),
        status: v.string(),
        evidence: v.string(),
        explanation: v.string(),
      })),
      unaddressedFeedback: v.array(v.object({
        feedbackId: v.string(),
        feedbackType: v.string(),
        originalContent: v.string(),
        status: v.string(),
        evidence: v.string(),
        explanation: v.string(),
      })),
      partiallyAddressedFeedback: v.array(v.object({
        feedbackId: v.string(),
        feedbackType: v.string(),
        originalContent: v.string(),
        status: v.string(),
        evidence: v.string(),
        explanation: v.string(),
      })),
      overallVerdict: v.string(),
      verdictExplanation: v.string(),
      recommendations: v.array(v.object({
        priority: v.string(),
        description: v.string(),
        relatedFeedbackIds: v.array(v.string()),
      })),
      summary: v.string(),
    })),

    error: v.optional(v.string()),

    createdAt: v.number(),
    startedAt: v.optional(v.number()),
    completedAt: v.optional(v.number()),
  })
    .index("by_bep", ["bepId"])
    .index("by_version", ["versionId"])
    .index("by_status", ["status"]),

  userStances: defineTable({
    bepId: v.id("beps"),
    versionId: v.id("bepVersions"),
    userId: v.id("users"),

    stance: userStance,
    comment: v.optional(v.string()),

    createdAt: v.number(),
    updatedAt: v.number(),
  })
    .index("by_bep", ["bepId"])
    .index("by_bep_version", ["bepId", "versionId"])
    .index("by_user", ["userId"])
    .index("by_bep_user", ["bepId", "userId"])
    .index("by_version_user", ["versionId", "userId"]),

  summaries: defineTable({
    bepId: v.id("beps"),

    commentIds: v.array(v.id("comments")),
    periodStart: v.number(),
    periodEnd: v.number(),

    content: v.string(),
    themes: v.optional(v.array(v.object({
      name: v.string(),
      summary: v.string(),
      sentiment: v.union(v.literal("positive"), v.literal("neutral"), v.literal("concern")),
      commentIds: v.array(v.id("comments")),
    }))),
    suggestedUpdates: v.optional(v.array(v.object({
      target: v.string(),
      action: v.union(v.literal("add"), v.literal("update"), v.literal("remove")),
      content: v.string(),
      rationale: v.string(),
    }))),

    status: summaryStatus,
    reviewedBy: v.optional(v.id("users")),
    reviewedAt: v.optional(v.number()),

    model: v.string(),
    promptVersion: v.string(),

    createdAt: v.number(),
  })
    .index("by_bep", ["bepId"])
    .index("by_bep_status", ["bepId", "status"]),

  apiTokens: defineTable({
    userId: v.id("users"),
    token: v.string(),
    createdAt: v.number(),
  })
    .index("by_token", ["token"])
    .index("by_user", ["userId"]),

  bcsDocs: defineTable({
    number: v.number(),
    title: v.string(),
    status: bepStatus,
    authors: v.array(v.string()),
    currentVersion: v.number(),
    createdAt: v.number(),
    updatedAt: v.number(),
    slackThreadTs: v.optional(v.string()),
    shepherds: v.optional(v.array(v.string())),
    implementedBy: v.optional(v.array(v.string())),
    openComments: v.optional(v.number()),
    commenters: v.optional(v.array(v.string())),
    openIssues: v.optional(v.number()),
  }).index("by_number", ["number"]),

  bcsDocVersions: defineTable({
    docId: v.id("bcsDocs"),
    version: v.number(),
    note: v.optional(v.string()),
    createdBy: v.string(),
    createdAt: v.number(),
    pages: v.optional(v.array(bcsPageOutline)),
    changed: v.optional(v.array(v.string())),
  }).index("by_doc_version", ["docId", "version"]),

  bcsVersionPages: defineTable({
    docId: v.id("bcsDocs"),
    version: v.number(),
    slug: v.optional(v.string()),
    format: v.optional(bcsPageFormat),
    content: v.optional(v.string()),
    html: v.optional(v.string()),
  })
    .index("by_doc_version", ["docId", "version"])
    .index("by_doc_version_slug", ["docId", "version", "slug"]),

  bcsComments: defineTable({
    docId: v.id("bcsDocs"),
    page: v.string(),
    version: v.number(),
    anchor: v.optional(v.object({ block: v.string(), text: v.string() })),
    parentId: v.optional(v.id("bcsComments")),
    author: v.string(),
    agent: v.optional(v.string()),
    body: v.string(),
    type: v.optional(commentType),
    reactions: v.optional(
      v.object({
        thumbsUp: v.optional(v.array(v.string())),
        thumbsDown: v.optional(v.array(v.string())),
        heart: v.optional(v.array(v.string())),
        thinking: v.optional(v.array(v.string())),
      })
    ),
    editedAt: v.optional(v.number()),
    deleted: v.optional(v.boolean()),
    resolved: v.boolean(),
    resolvedBy: v.optional(v.string()),
    resolvedAt: v.optional(v.number()),
    createdAt: v.number(),
  })
    .index("by_doc", ["docId"])
    .index("by_parent", ["parentId"]),

  bcsDecisions: defineTable({
    docId: v.id("bcsDocs"),
    title: v.string(),
    description: v.string(),
    rationale: v.optional(v.string()),
    sourceCommentIds: v.array(v.id("bcsComments")),
    participants: v.array(v.string()),
    decidedBy: v.string(),
    decidedAt: v.number(),
    createdAt: v.number(),
  }).index("by_doc", ["docId"]),

  bcsIssues: defineTable({
    docId: v.id("bcsDocs"),
    title: v.string(),
    description: v.optional(v.string()),
    raisedBy: v.string(),
    assignedTo: v.optional(v.string()),
    sourceCommentId: v.optional(v.id("bcsComments")),
    resolved: v.boolean(),
    resolution: v.optional(v.string()),
    resolvedBy: v.optional(v.string()),
    resolvedAt: v.optional(v.number()),
    createdAt: v.number(),
  }).index("by_doc", ["docId"]),

  bcsStances: defineTable({
    docId: v.id("bcsDocs"),
    version: v.number(),
    author: v.string(),
    stance: userStance,
    comment: v.optional(v.string()),
    createdAt: v.number(),
    updatedAt: v.number(),
  })
    .index("by_doc_version", ["docId", "version"])
    .index("by_doc_version_author", ["docId", "version", "author"]),
});
