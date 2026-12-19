import type { ReactNode } from 'react';
import Footer from './footer';
import Nav from './nav';
import { SectionViews } from './track';
import '@/app/(home)/styles/v3.css';
import '@/app/(home)/styles/home.css';

export function PageShell({ children }: { children: ReactNode }) {
  return (
    <div className="v3-page v4-page min-h-screen flex flex-col">
      <Nav />
      <main className="flex-1" id="main">
        {children}
      </main>
      <Footer />
      <SectionViews />
    </div>
  );
}

export const PAGE_WRAP = 'v3-wrap mx-auto px-(--frame-pad)';
