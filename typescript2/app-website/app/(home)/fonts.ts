import localFont from 'next/font/local';

const geist = localFont({
  display: 'swap',
  src: './fonts/Geist.woff2',
  variable: '--font-geist',
  weight: '100 900',
});
const lexend = localFont({
  display: 'swap',
  src: './fonts/Lexend.woff2',
  variable: '--font-lexend',
  weight: '100 900',
});
const jetbrainsMono = localFont({
  display: 'swap',
  src: './fonts/JetBrainsMono.woff2',
  variable: '--font-jetbrains-mono',
  weight: '100 800',
});
const geistPixel = localFont({
  display: 'swap',
  src: './fonts/GeistPixel-Square.otf',
  variable: '--font-geist-pixel',
});

export const FONT_VARIABLES = `${geist.variable} ${lexend.variable} ${jetbrainsMono.variable} ${geistPixel.variable}`;
