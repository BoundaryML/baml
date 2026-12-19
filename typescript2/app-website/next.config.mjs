/** biome-ignore-all assist/source/useSortedKeys: config reads top-down, not alphabetically */

import path, { dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { withBaml } from '@boundaryml/baml-nextjs-plugin';

const __dirname = dirname(fileURLToPath(import.meta.url));

const nextConfig = {
  eslint: { ignoreDuringBuilds: true },
  reactStrictMode: true,
  typescript: { ignoreBuildErrors: true },
  outputFileTracingRoot: fileURLToPath(new URL('../../', import.meta.url)),
  outputFileTracingIncludes: {
    '/api/og': ['./components/og/**'],
    '/api/markdown-page': ['./content/*.md'],
    '/**': [
      '../node_modules/.pnpm/next@*/node_modules/next/dist/compiled/source-map/**',
      '../node_modules/.pnpm/next@*/node_modules/next/dist/compiled/stacktrace-parser/**',
      '../node_modules/.pnpm/next@*/node_modules/next/dist/compiled/babel/code-frame.js',
      '../node_modules/.pnpm/next@*/node_modules/next/dist/compiled/babel/package.json',
      '../node_modules/.pnpm/next@*/node_modules/next/dist/compiled/ws/**',
      '../node_modules/.pnpm/next@*/node_modules/next/dist/compiled/babel-code-frame/**',
    ],
  },
  poweredByHeader: false,
  async redirects() {
    return [
      {
        source: '/docs',
        destination: 'https://developer.boundaryml.com/',
        permanent: true,
      },
      {
        source: '/changelog',
        destination: '/blog?tags=release#blog-all',
        permanent: true,
      },
      {
        source: '/changelog.md',
        destination: '/blog?tags=release#blog-all',
        permanent: true,
      },
      {
        source: '/blog/teaching-agents-to-write-beautiful-baml',
        destination: '/blog/teaching-agents-to-write-maintainable-code',
        permanent: true,
      },
      {
        source: '/explore',
        destination: '/',
        permanent: false,
      },
      {
        source: '/built-with-baml',
        destination: '/',
        permanent: true,
      },
      {
        source: '/hi',
        destination: '/',
        permanent: false,
      },
      {
        source: '/learn6',
        destination: '/',
        permanent: true,
      },
      {
        source: '/playground',
        destination: 'https://promptfiddle.com/',
        permanent: false,
      },
      {
        source: '/chat',
        destination: 'https://dashboard.boundaryml.com/chat',
        permanent: true,
      },
      {
        source: '/ask',
        destination: '/aiesyd26/ask',
        permanent: false,
      },
      {
        source: '/discord',
        destination: 'https://discord.gg/yzaTpQ3tdT',
        permanent: true,
      },
      {
        source: '/telemetry',
        destination:
          'https://github.com/BoundaryML/baml/blob/canary/TELEMETRY.md',
        permanent: false,
      },
      {
        source: '/jobs',
        destination: 'https://github.com/BoundaryML/baml/tree/canary/jobs',
        permanent: false,
      },
      {
        source: '/thesis',
        destination: '/',
        permanent: true,
      },
      {
        source: '/what-is-baml',
        destination: '/',
        permanent: true,
      },
      ...(process.env.NODE_ENV === 'development'
        ? []
        : [{ source: '/baml', destination: '/', permanent: false }]),
      {
        source: '/baml-intro',
        destination: '/',
        permanent: true,
      },
      {
        source: '/bamlcode/:path*',
        destination: '/',
        permanent: true,
      },
      {
        source: '/solutions',
        destination: '/',
        permanent: true,
      },
      {
        source: '/atb',
        destination: '/',
        permanent: true,
      },
      {
        source: '/explore-legacy',
        destination: '/',
        permanent: true,
      },
    ];
  },
  async rewrites() {
    return [
      {
        source: '/aiesyd26',
        destination: '/aiesyd26.html',
      },
      {
        source: '/aiesyd26/deck',
        destination: '/aiesyd26/deck.html',
      },
      {
        source: '/relay-JkOu/static/:path*',
        destination: 'https://us-assets.i.posthog.com/static/:path*',
      },
      {
        source: '/relay-JkOu/:path*',
        destination: 'https://us.i.posthog.com/:path*',
      },
      {
        source: '/relay-JkOu/flags',
        destination: 'https://us.i.posthog.com/flags',
      },
    ];
  },
  skipTrailingSlashRedirect: true,
  images: {
    remotePatterns: [
      { hostname: 'images.unsplash.com' },
      { hostname: 'gravatar.com' },
      { hostname: 'avatars.githubusercontent.com' },
      { hostname: 'cloudflare-ipfs.com' },
      { hostname: 'lh3.googleusercontent.com' },
      { hostname: 'media.licdn.com' },
      { hostname: 'img.clerk.com' },
      { hostname: 'image.tmdb.org' },
      { hostname: 'picsum.photos' },
      { hostname: 'randomuser.me' },
      { hostname: 'cdn.brandfetch.io' },
      { hostname: 'img.youtube.com' },
      {
        protocol: 'https',
        hostname: 'mintlify.s3-us-west-1.amazonaws.com',
      },
      {
        protocol: 'https',
        hostname: 'my.spline.design',
      },
      {
        protocol: 'https',
        hostname: 'img.shields.io',
      },
    ],
  },
  experimental: {
    webpackMemoryOptimizations: true,
    optimizeCss: false,
    mdxRs: false,
    browserDebugInfoInTerminal: true,

    devtoolSegmentExplorer: true,

    enablePrerenderSourceMaps: false,
    globalNotFound: true,
    scrollRestoration: true,
  },
  transpilePackages: [
    'unist-util-visit',
    'mdast',
    '@b/pkg-playground',
    '@b/pkg-proto',
  ],
  serverExternalPackages: ['shiki', '@boundaryml/baml'],

  webpack: (config, { dev, webpack, nextRuntime }) => {
    config.module.rules.push({
      test: /\.node$/,
      use: [
        {
          loader: 'nextjs-node-loader',
          options: {
            outputPath: config.output.path,
          },
        },
      ],
    });

    config.module.rules.push({
      test: /\.jsonl$/,
      use: [
        {
          loader: path.resolve(__dirname, './jsonl-loader.js'),
        },
      ],
    });

    if (!dev) {
      config.optimization.minimizer = config.optimization.minimizer.filter(
        (minimizer) => {
          const ctorName = minimizer.constructor?.name ?? '';
          const snippet = String(minimizer);
          return (
            !ctorName.includes('CssMinimizer') &&
            !snippet.includes('css-minimizer-plugin')
          );
        },
      );
    }

    if (nextRuntime !== 'edge') {
      config.experiments = {
        ...config.experiments,
        asyncWebAssembly: true,
        syncWebAssembly: true,
        topLevelAwait: true,
        layers: true,
      };
    }

    config.plugins.push(
      new webpack.IgnorePlugin({ resourceRegExp: /^source-map-support$/ }),
    );

    return config;
  },
};

const configWithPlugins = withBaml()(nextConfig);

export default configWithPlugins;
