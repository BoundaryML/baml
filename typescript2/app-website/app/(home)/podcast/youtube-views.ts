import snapshot from './youtube-views.json';

const SNAPSHOT: Record<string, number> = snapshot.views;
const LENGTHS: Record<string, number> = snapshot.seconds;

const PLAYLIST = 'PLi60mUelRAbFqfgymVfZttlkIyt0XHZjt';

export type FeedVideo = { id: string; published: string; views: number };

export async function fetchPlaylistVideos(): Promise<FeedVideo[]> {
  try {
    const res = await fetch(
      `https://www.youtube.com/feeds/videos.xml?playlist_id=${PLAYLIST}`,
      { next: { revalidate: 3600 }, signal: AbortSignal.timeout(5000) },
    );
    if (!res.ok) return [];
    const xml = await res.text();
    return [...xml.matchAll(/<entry>([\s\S]*?)<\/entry>/g)].flatMap(([, e]) => {
      const id = e.match(/<yt:videoId>([^<]+)</)?.[1];
      const published = e.match(/<published>([^<]+)</)?.[1];
      const views = Number(e.match(/views="(\d+)"/)?.[1] ?? 0);
      return id && published ? [{ id, published, views }] : [];
    });
  } catch {
    return [];
  }
}

export function viewsFor(id: string, feed: FeedVideo[]): number | undefined {
  const counts = [feed.find((v) => v.id === id)?.views, SNAPSHOT[id]].filter(
    (n): n is number => n !== undefined,
  );
  return counts.length > 0 ? Math.max(...counts) : undefined;
}

export function lengthFor(id: string): number | undefined {
  return LENGTHS[id];
}

export function formatLength(total: number): string {
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = String(total % 60).padStart(2, '0');
  return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${s}` : `${m}:${s}`;
}

export function formatViews(n: number): string {
  if (n < 1000) return String(n);
  if (n < 10_000) return `${(n / 1000).toFixed(1).replace(/\.0$/, '')}K`;
  if (n < 1_000_000) return `${Math.round(n / 1000)}K`;
  return `${(n / 1_000_000).toFixed(1).replace(/\.0$/, '')}M`;
}
