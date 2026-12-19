import type { ReactNode } from 'react';
import Book from '@/components/home/book';
import Footer from '@/components/home/footer';
import Nav from '@/components/home/nav';
import { CtaClicks, SectionViews } from '@/components/home/track';
import '../../styles/v3.css';
import '../../styles/home.css';

export function BlogShell({ children }: { children: ReactNode }) {
  return (
    <div className="v3-page v4-page blog-page min-h-screen flex flex-col">
      <Nav current="blog" />
      <main className="flex-1" id="main">
        {children}
        <Book />
      </main>
      <Footer />
      <SectionViews />
      <CtaClicks />
    </div>
  );
}

export const BLOG_WRAP = 'v3-wrap mx-auto px-(--frame-pad)';
