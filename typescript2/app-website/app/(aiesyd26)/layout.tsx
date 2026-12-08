import type { Metadata, Viewport } from 'next';
import localFont from 'next/font/local';
import './aiesyd26.css';

// The root layout for the AI Engineer Sydney 2026 workshop pages. They stand apart from the site:
// no nav, footer, Tailwind or dark theme, and they match the workshop guide at /aiesyd26 (a static
// file built in BoundaryML/agent-workshop) instead.

const geist = localFont({
  display: 'swap',
  src: '../(home)/fonts/Geist.woff2',
  variable: '--font-geist',
  weight: '100 900',
});

export const metadata: Metadata = {
  robots: { follow: false, index: false },
  title: {
    default: 'BAML agent workshop',
    template: '%s | BAML agent workshop',
  },
};

export const viewport: Viewport = {
  colorScheme: 'light',
  themeColor: '#ffffff',
};

export default function Layout({ children }: { children: React.ReactNode }) {
  return (
    <html className={geist.variable} lang="en">
      <body>{children}</body>
    </html>
  );
}
