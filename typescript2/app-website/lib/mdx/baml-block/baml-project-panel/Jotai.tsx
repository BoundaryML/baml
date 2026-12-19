/* eslint-disable @typescript-eslint/no-unsafe-call */
/* eslint-disable @typescript-eslint/no-unsafe-assignment */
'use client';

import { Provider, type createStore } from 'jotai';

export default function JotaiProvider({
  children,
  store,
}: {
  children: React.ReactNode;
  store?: ReturnType<typeof createStore>;
}) {
  return <Provider store={store}>{children}</Provider>;
}
