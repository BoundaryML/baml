import type { ProjectUpdate } from './worker-protocol';

export type NotReadyProjects = ReadonlySet<string>;

export const NO_NOT_READY_PROJECTS: NotReadyProjects = new Set<string>();

export function markProjectNotReady(
  state: NotReadyProjects,
  project: string,
): NotReadyProjects {
  if (state.has(project)) return state;
  const next = new Set(state);
  next.add(project);
  return next;
}

export function applyProjectUpdateToGating(
  state: NotReadyProjects,
  project: string,
  update: Pick<ProjectUpdate, 'isBexCurrent'>,
): NotReadyProjects {
  if (!update.isBexCurrent || !state.has(project)) return state;
  const next = new Set(state);
  next.delete(project);
  return next;
}

export function isRunGated(
  state: NotReadyProjects,
  project: string | null | undefined,
  update: Pick<ProjectUpdate, 'isBexCurrent'> | undefined,
): boolean {
  if (project == null) return false;
  if (state.has(project)) return true;
  return update != null && !update.isBexCurrent;
}
