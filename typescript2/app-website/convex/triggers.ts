import {
  customCtx,
  customMutation,
} from 'convex-helpers/server/customFunctions';
import { Triggers } from 'convex-helpers/server/triggers';

import { internal } from './_generated/api';
import type { DataModel } from './_generated/dataModel';
import {
  internalMutation as rawInternalMutation,
  mutation as rawMutation,
} from './_generated/server';

const triggers = new Triggers<DataModel>();

triggers.register('councilSubmissions', async (ctx, change) => {
  if (change.operation === 'insert') {
    await ctx.scheduler.runAfter(0, internal.loops.onboard, {
      submissionId: change.id,
    });
    await ctx.scheduler.runAfter(0, internal.discord.assignRole, {
      submissionId: change.id,
    });
  }
});

export const mutation = customMutation(rawMutation, customCtx(triggers.wrapDB));
export const internalMutation = customMutation(
  rawInternalMutation,
  customCtx(triggers.wrapDB),
);
