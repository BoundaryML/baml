'use client';

import React, { Suspense } from 'react';
import Loading from './_components/loading-bar';

const TestResultsTable = React.lazy(
  () => import('./_components/test-results-table'),
);

// const TestResultsTable = dynamic(
//   () => import("./_components/test-results-table")
// );

export default function DataComponent() {
  return (
    <Suspense fallback={<Loading />}>
      <TestResultsTable />
    </Suspense>
  );
}
