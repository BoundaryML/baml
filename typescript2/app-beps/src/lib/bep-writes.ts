// The BEP writes the browser may ask for, through /api/beps/write. Server only.
//
// The browser cannot call Convex mutations itself: they need the server secret. `actor` names the
// argument that says who is acting; the server fills it in from the signed cookie, whatever the
// browser sent, so nobody can act as someone else.
import type { FunctionReference } from "convex/server";
import { api } from "../../convex/_generated/api";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Write = { mutation: FunctionReference<"mutation", "public", any, unknown>; actor?: string };

export const BEP_WRITES = new Map<string, Write>([
  ["beps:create", { mutation: api.beps.create, actor: "userId" }],
  ["beps:update", { mutation: api.beps.update, actor: "userId" }],
  ["beps:importVersion", { mutation: api.beps.importVersion, actor: "userId" }],
  ["beps:updateStatus", { mutation: api.beps.updateStatus }],
  ["beps:toggleGoodReference", { mutation: api.beps.toggleGoodReference }],
  ["comments:add", { mutation: api.comments.add, actor: "authorId" }],
  ["comments:remove", { mutation: api.comments.remove }],
  ["comments:resolve", { mutation: api.comments.resolve, actor: "userId" }],
  ["comments:unresolve", { mutation: api.comments.unresolve }],
  ["comments:toggleReaction", { mutation: api.comments.toggleReaction, actor: "userId" }],
  ["decisions:create", { mutation: api.decisions.create }],
  ["decisions:createFromComment", { mutation: api.decisions.createFromComment, actor: "userId" }],
  ["decisions:update", { mutation: api.decisions.update }],
  ["decisions:remove", { mutation: api.decisions.remove }],
  ["decisions:attachComment", { mutation: api.decisions.attachComment }],
  ["issues:create", { mutation: api.issues.create, actor: "raisedBy" }],
  ["issues:createFromComment", { mutation: api.issues.createFromComment, actor: "userId" }],
  ["issues:update", { mutation: api.issues.update }],
  ["issues:resolve", { mutation: api.issues.resolve }],
  ["issues:reopen", { mutation: api.issues.reopen }],
  ["issues:remove", { mutation: api.issues.remove }],
  ["issues:attachComment", { mutation: api.issues.attachComment }],
  ["userStances:setStance", { mutation: api.userStances.setStance, actor: "userId" }],
  ["presence:heartbeat", { mutation: api.presence.heartbeat, actor: "userId" }],
  ["presence:leave", { mutation: api.presence.leave, actor: "userId" }],
  ["analysisJobs:retry", { mutation: api.analysisJobs.retry }],
  [
    "users:updateRoleWithPermissions",
    { mutation: api.users.updateRoleWithPermissions, actor: "requesterId" },
  ],
]);
