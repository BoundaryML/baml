import { isoPostDate } from './format';
import type { Post } from './get-posts';

export const TOPICS = [
  { key: 'research', label: 'Research' },
  { key: 'engineering', label: 'Engineering' },
  { key: 'tutorials', label: 'Tutorials' },
  { key: 'announcements', label: 'Announcements' },
] as const;

export type Topic = (typeof TOPICS)[number]['key'];

const ALIASES: Record<string, Topic> = { 'launch week': 'announcements' };

export function isTopic(key: string): key is Topic {
  return TOPICS.some((t) => t.key === key);
}

export function topicsOf(post: Post): Topic[] {
  const out: Topic[] = [];
  for (const tag of post.tags ?? []) {
    const key = tag.trim().toLowerCase();
    const topic = ALIASES[key] ?? (isTopic(key) ? key : undefined);
    if (topic && !out.includes(topic)) out.push(topic);
  }
  return out;
}

export function topicLabel(post: Post) {
  if (post.type === 'release') return 'Release';
  const first = topicsOf(post)[0];
  const label = TOPICS.find((t) => t.key === first)?.label;
  if (label) return label;
  const tag = post.tags?.[0]?.trim();
  return tag ? tag[0].toUpperCase() + tag.slice(1) : undefined;
}

export function isListed(post: Post) {
  return Boolean(post.isPublished) && !post.archived;
}

const INDEX_SINCE = '2026-09-12';

export function isOnIndex(post: Post) {
  return isListed(post) && isoPostDate(post.date) >= INDEX_SINCE;
}

export const LAUNCH_WEEK_PREFIX = 'launch-week-day-';
