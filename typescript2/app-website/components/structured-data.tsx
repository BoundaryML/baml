import boundaryIcon from '@boundaryml/brand/logo/favicon/boundary/apple-touch-icon.png';

// Resolve the public base URL the same way app/_lib/metadata.ts and the root
// layout do, so canonical @id values match the rest of the site's metadata.
const SITE_URL =
  process.env.NEXT_PUBLIC_BASE_URL ??
  (process.env.VERCEL_PROJECT_PRODUCTION_URL
    ? `https://${process.env.VERCEL_PROJECT_PRODUCTION_URL}`
    : 'http://localhost:3000');

const ORGANIZATION_ID = `${SITE_URL}/#organization`;
const WEBSITE_ID = `${SITE_URL}/#website`;

const ORGANIZATION_NAME = 'Boundary';
const ORGANIZATION_LOGO = `${SITE_URL}${boundaryIcon.src}`;

const SAME_AS = [
  'https://github.com/boundaryml',
  'https://twitter.com/boundaryml',
  'https://boundaryml.com/discord',
  'https://linkedin.com/company/boundaryml',
  'https://youtube.com/@boundaryml',
];

function toAbsoluteUrl(pathOrUrl: string): string {
  if (/^https?:\/\//.test(pathOrUrl)) return pathOrUrl;
  return `${SITE_URL}${pathOrUrl.startsWith('/') ? '' : '/'}${pathOrUrl}`;
}

function toIsoDate(value: string): string {
  const parsed = new Date(value);
  return Number.isNaN(parsed.getTime()) ? value : parsed.toISOString();
}

function JsonLd({ data }: { data: Record<string, unknown> }) {
  // JSON-LD must be serialized into a raw <script> tag; the payload is our own
  // static data, so the dangerouslySetInnerHTML lint here is expected.
  return (
    <script
      // biome-ignore lint/security/noDangerouslySetInnerHtml: JSON-LD has to be a raw script tag, and the data is our own
      dangerouslySetInnerHTML={{ __html: JSON.stringify(data) }}
      type="application/ld+json"
    />
  );
}

export function SiteStructuredData() {
  const data = {
    '@context': 'https://schema.org',
    '@graph': [
      {
        '@id': ORGANIZATION_ID,
        '@type': 'Organization',
        legalName: 'Gloo Chat, Inc.',
        logo: ORGANIZATION_LOGO,
        name: ORGANIZATION_NAME,
        sameAs: SAME_AS,
        url: `${SITE_URL}/`,
      },
      {
        '@id': WEBSITE_ID,
        '@type': 'WebSite',
        name: ORGANIZATION_NAME,
        publisher: { '@id': ORGANIZATION_ID },
        url: `${SITE_URL}/`,
      },
    ],
  };

  return <JsonLd data={data} />;
}

export function ArticleStructuredData({
  headline,
  description,
  datePublished,
  dateModified,
  authorName,
  image,
  url,
}: {
  headline: string;
  description: string;
  datePublished: string;
  dateModified?: string;
  authorName?: string;
  image: string;
  url: string;
}) {
  const canonicalUrl = toAbsoluteUrl(url);
  const data = {
    '@context': 'https://schema.org',
    '@type': 'Article',
    author: authorName
      ? { '@type': 'Person', name: authorName }
      : {
          '@id': ORGANIZATION_ID,
          '@type': 'Organization',
          name: ORGANIZATION_NAME,
        },
    datePublished: toIsoDate(datePublished),
    description,
    headline,
    image: toAbsoluteUrl(image),
    mainEntityOfPage: { '@id': canonicalUrl, '@type': 'WebPage' },
    publisher: {
      '@id': ORGANIZATION_ID,
      '@type': 'Organization',
      logo: { '@type': 'ImageObject', url: ORGANIZATION_LOGO },
      name: ORGANIZATION_NAME,
    },
    url: canonicalUrl,
    ...(dateModified ? { dateModified: toIsoDate(dateModified) } : {}),
  };

  return <JsonLd data={data} />;
}

export function SoftwareApplicationStructuredData() {
  const data = {
    '@context': 'https://schema.org',
    '@type': 'SoftwareApplication',
    applicationCategory: 'DeveloperApplication',
    name: 'BAML',
    offers: {
      '@type': 'Offer',
      price: '0',
      priceCurrency: 'USD',
    },
    operatingSystem: 'macOS, Windows, Linux',
    publisher: { '@id': ORGANIZATION_ID },
    url: `${SITE_URL}/`,
  };

  return <JsonLd data={data} />;
}
