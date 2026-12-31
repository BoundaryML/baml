'use client';

import dynamic from 'next/dynamic';

const BamlBlock = dynamic(() => import('./baml-block-2'), {
  ssr: false,
});

export default BamlBlock;
