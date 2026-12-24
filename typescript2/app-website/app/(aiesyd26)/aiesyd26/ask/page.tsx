import type { Metadata } from 'next';
import { Suspense } from 'react';
import AskBoard from './_components/ask-board';

export const metadata: Metadata = {
  description:
    'Ask a question at the BAML agent workshop, AI Engineer Sydney 2026, and upvote the ones you want answered.',
  title: 'Ask a question',
};

/** The live question board for the AI Engineer Sydney 2026 workshop, linked as ba.ml/ask.
 *  `?admin` adds the moderator controls and a QR code to put on screen. */
export default function Page() {
  return (
    <main className="ask">
      <Suspense>
        <AskBoard />
      </Suspense>
    </main>
  );
}
