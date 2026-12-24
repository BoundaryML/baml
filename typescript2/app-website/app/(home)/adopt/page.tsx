import { createMetadata } from '@/app/_lib/metadata';
import { AdoptGuide } from '@/components/adopt/guide';
import { highlightAll } from '@/components/adopt/highlight';
import { PageShell } from '@/components/home/page-shell';

export const metadata = createMetadata({
  description:
    'Adopt BAML one function at a time or write new services in BAML, with hyperobservability in production through Boundary Cloud.',
  ogSubtitle: 'Incrementally adoptable.',
  ogTitle: 'Adopting Boundary and BAML',
  path: '/adopt',
  title: 'Adopting Boundary and BAML',
});

// Each homepage adoption card links to its route here. How BAML works is its own page.

export default async function Page() {
  const html = await highlightAll();
  return (
    <PageShell>
      <AdoptGuide html={html} />
    </PageShell>
  );
}
