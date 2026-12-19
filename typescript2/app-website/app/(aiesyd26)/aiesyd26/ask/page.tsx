import type { Metadata } from 'next';
import { Suspense } from 'react';
import AskBoard from './_components/ask-board';

export const metadata: Metadata = {
  description:
    'Ask a question at the BAML agent workshop, AI Engineer Sydney 2026, and upvote the ones you want answered.',
  title: 'Ask a question',
};

export default function Page() {
  return (
    <main className="ask">
      <Suspense>
        <AskBoard />
      </Suspense>
    </main>
  );
}
