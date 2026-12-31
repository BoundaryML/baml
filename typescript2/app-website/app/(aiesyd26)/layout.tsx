import type { Metadata, Viewport } from 'next';
import localFont from 'next/font/local';
import './aiesyd26.css';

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
