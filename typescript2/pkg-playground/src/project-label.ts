export interface ProjectEntry {
  path: string;
  name?: string;
}

function basename(path: string): string {
  const trimmed = path.replace(/[/\\]+$/, '');
  const cut = Math.max(trimmed.lastIndexOf('/'), trimmed.lastIndexOf('\\'));
  return cut === -1 ? trimmed : trimmed.slice(cut + 1);
}

export function projectLabel(path: string, name?: string): string {
  if (name) {
    return name;
  }
  const directory = basename(path);
  if (directory !== 'baml_src') {
    return directory || path;
  }
  const parent = basename(
    path.replace(/[/\\]+$/, '').slice(0, -directory.length),
  );
  return parent || directory;
}

export function toProjectEntry(project: ProjectEntry | string): ProjectEntry {
  return typeof project === 'string' ? { path: project } : project;
}

function segments(path: string): string[] {
  return path
    .replace(/[/\\]+$/, '')
    .split(/[/\\]+/)
    .filter(Boolean);
}

function labelCandidates(project: ProjectEntry): string[] {
  const parts = segments(project.path);
  const base = projectLabel(project.path, project.name);
  const consumed = !project.name && parts.at(-1) === 'baml_src' ? 2 : 1;
  const ancestors = parts.slice(0, Math.max(0, parts.length - consumed));
  const candidates = [base];
  for (let depth = 1; depth <= ancestors.length; depth++) {
    candidates.push(
      [...ancestors.slice(ancestors.length - depth), base].join('/'),
    );
  }
  return candidates;
}

export function projectLabels(projects: ProjectEntry[]): Map<string, string> {
  const groups = new Map<string, ProjectEntry[]>();
  for (const project of projects) {
    const label = projectLabel(project.path, project.name);
    const group = groups.get(label);
    if (group) {
      group.push(project);
    } else {
      groups.set(label, [project]);
    }
  }

  const labels = new Map<string, string>();
  for (const group of groups.values()) {
    const first = group[0];
    if (group.length === 1 && first) {
      labels.set(first.path, projectLabel(first.path, first.name));
      continue;
    }
    const candidates = group.map(labelCandidates);
    const deepest = Math.max(...candidates.map((one) => one.length - 1));
    let depth = 0;
    for (let next = 1; next <= deepest; next++) {
      const distinct = new Set(
        candidates.map((one) => one[Math.min(next, one.length - 1)]),
      );
      depth = next;
      if (distinct.size === candidates.length) {
        break;
      }
    }
    const distinct = new Set(
      candidates.map((one) => one[Math.min(depth, one.length - 1)]),
    );
    group.forEach((project, index) => {
      const own = candidates[index];
      labels.set(
        project.path,
        distinct.size === candidates.length && own
          ? (own[Math.min(depth, own.length - 1)] ?? project.path)
          : project.path,
      );
    });
  }
  return labels;
}
