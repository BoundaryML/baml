import { createMetadata } from '@/app/_lib/metadata';
import { CLOUD_EARLY_ACCESS_DATA } from '@/lib/cloud-plans';

// The page's metadata lives in this server layout.
export const metadata = createMetadata({
  description: `BAML is free and open source. Start with ${CLOUD_EARLY_ACCESS_DATA} of captured data per month on Hosted Cloud, or deploy Boundary Cloud in your own environment with BYOC.`,
  ogTitle: 'Pricing',
  path: '/pricing',
  title: 'Pricing',
});

/** Renders the pricing page unchanged. The layout exists only to carry the page's metadata. */
export default function PricingLayout({
  children,
}: {
  children: React.ReactNode;
}) {
  return children;
}
