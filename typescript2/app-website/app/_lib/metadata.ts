import type { Metadata } from 'next';

// Resolve the public base URL from the deployment's own production domain
// (e.g. new.boundaryml.com) rather than hardcoding a host — otherwise og:image
// and canonical URLs point at a different site than the one being served.
export const SITE_URL =
  process.env.NEXT_PUBLIC_BASE_URL ??
  (process.env.VERCEL_PROJECT_PRODUCTION_URL
    ? `https://${process.env.VERCEL_PROJECT_PRODUCTION_URL}`
    : 'http://localhost:3000');

export const TWITTER_HANDLE = '@boundaryml';

export function ogImagePath(opts: {
  title: string;
  description?: string;
  podcast?: boolean;
  team?: boolean;
}): string {
  const search = new URLSearchParams();
  search.set('title', opts.title);
  if (opts.description) search.set('desc', opts.description);
  if (opts.podcast) search.set('podcast', '1');
  if (opts.team) search.set('team', '1');
  return `/api/og?${search.toString()}`;
}

export interface CreateMetadataOptions {
  title: string;
  description: string;
  /** Path for canonical + og:url, e.g. "/quickstart". Defaults to "/". */
  path?: string;
  eyebrow?: string;
  ogTitle?: string;
  ogSubtitle?: string;
  podcast?: boolean;
  team?: boolean;
  titleAbsolute?: string;
  image?: string;
  type?: 'website' | 'article';
  keywords?: string | string[];
  indexable?: boolean;
}

export function createMetadata({
  title,
  description,
  path = '/',
  ogTitle,
  ogSubtitle,
  titleAbsolute,
  image,
  type = 'website',
  keywords,
  indexable = true,
  podcast,
  team,
}: CreateMetadataOptions): Metadata {
  const normalizedPath = path.startsWith('/') ? path : `/${path}`;
  const url = `${SITE_URL}${normalizedPath}`;
  const cardTitle = ogTitle ?? title;
  const ogImage =
    image ??
    ogImagePath({
      description: ogSubtitle,
      podcast,
      team,
      title: cardTitle,
    });

  return {
    alternates: { canonical: url },
    description,
    keywords,
    openGraph: {
      description,
      images: [{ alt: cardTitle, height: 630, url: ogImage, width: 1200 }],
      locale: 'en_US',
      siteName: 'BAML',
      title: cardTitle,
      type,
      url,
    },
    title: titleAbsolute ? { absolute: titleAbsolute } : title,
    twitter: {
      card: 'summary_large_image',
      creator: TWITTER_HANDLE,
      description,
      images: [ogImage],
      site: TWITTER_HANDLE,
      title: cardTitle,
    },
    ...(indexable ? {} : { robots: { follow: false, index: false } }),
  };
}

export const OG_SITE = {
  images: [
    {
      alt: 'Boundary: the hyper-observable programming language',
      height: 630,
      type: 'image/png',
      url: ogImagePath({ title: 'The hyper-observable programming language' }),
      width: 1200,
    },
  ],
  locale: 'en_GB',
  siteName: 'Boundary',
};
