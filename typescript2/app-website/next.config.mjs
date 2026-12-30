/** biome-ignore-all assist/source/useSortedKeys: config reads top-down, not alphabetically */

import path, { dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { withBaml } from '@boundaryml/baml-nextjs-plugin';

const __dirname = dirname(fileURLToPath(import.meta.url));

/** @type {import('next').NextConfig} */
const nextConfig = {
  eslint: { ignoreDuringBuilds: true },
  reactStrictMode: true,
  typescript: { ignoreBuildErrors: true },
  // The CLI deploy uploads from the monorepo root (baml/), one level above
  // the pnpm workspace. Without an explicit tracing root, next's file
  // tracing and Vercel's function packaging disagree about the base path
  // and the function bundles lose next's runtime files (every lambda then
  // dies with MODULE_NOT_FOUND on next/dist internals).
  outputFileTracingRoot: fileURLToPath(new URL('../../', import.meta.url)),
  // Vercel's function tracing misses next's compiled source-map module
  // (loaded at runtime when enablePrerenderSourceMaps is on), which crashed
  // every serverless function with MODULE_NOT_FOUND on next/dist/compiled/
  // source-map. Force-include it in every function bundle.
  outputFileTracingIncludes: {
    // /api/og reads brand fonts + images from components/og via fs.
    '/api/og': ['./components/og/**'],
    // /api/markdown-page serves the checked-in alternate representations.
    '/api/markdown-page': ['./content/*.md'],
    // next's error-reporting path requires these compiled modules
    // dynamically; nft cannot see dynamic requires, so include them.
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
      // The CLI's telemetry notice links here; the canonical disclosure lives
      // in the repo. Temporary so a real /telemetry page can replace it later.
      {
        source: '/telemetry',
        destination:
          'https://github.com/BoundaryML/baml/blob/main/TELEMETRY.md',
        permanent: false,
      },
      {
        source: '/jobs',
        destination: 'https://github.com/BoundaryML/baml/tree/main/jobs',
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
      // /baml is written but not published yet (app/(home)/baml). Until it is, it goes to the
      // homepage, as it did before the page existed. `next dev` leaves the redirect out, so the
      // page can still be opened and worked on locally. The redirect is temporary so that no
      // browser remembers it once the page is live.
      //
      // To publish the page, remove this entry and add `/baml.md` back to middleware.ts,
      // lib/markdown-pages.ts and app/api/markdown-page/route.ts.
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
      // The AI Engineer Sydney 2026 workshop guide. It is the self-contained build of
      // BoundaryML/agent-workshop's page/ (`npm run build` there, then copy
      // dist/workshop.html over public/aiesyd26.html), served outside the site layout.
      {
        source: '/aiesyd26',
        destination: '/aiesyd26.html',
      },
      // The workshop's slide deck: plain HTML and JS in public/aiesyd26/. Its relative paths
      // (slides/, assets/, screenshots/) resolve against /aiesyd26/.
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
  // This is required to support PostHog trailing slash API requests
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

    // Disabled: with this on, the deployed Next server runtime requires
    // next/dist/compiled/source-map dynamically, which Vercel's function
    // tracing does not bundle; every serverless function then crashes with
    // MODULE_NOT_FOUND (incl. /api/og). Re-enable only with a verified fix.
    enablePrerenderSourceMaps: false,
    globalNotFound: true,
    scrollRestoration: true,
  },
  transpilePackages: ['unist-util-visit', 'mdast'],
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

    // Disable CSS minification to avoid cssnano issues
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

    // These experiments are needed for @gloo-ai/baml-schema-wasm-web in the
    // client/server bundles. Do NOT apply them to the Edge runtime — overriding
    // Next's stock Edge experiments (notably `layers`) produces a middleware
    // bundle that fails to initialize on Vercel Edge (MIDDLEWARE_INVOCATION_FAILED).
    if (nextRuntime !== 'edge') {
      config.experiments = {
        ...config.experiments,
        asyncWebAssembly: true,
        syncWebAssembly: true,
        topLevelAwait: true,
        layers: true,
      };
    }

    // `typescript` is bundled for the in-editor autocomplete (@valtown/codemirror-ts).
    // Its lib does an optional `require('source-map-support')`, which isn't a
    // dependency and uses Node APIs — stop webpack from trying to resolve it.
    config.plugins.push(
      new webpack.IgnorePlugin({ resourceRegExp: /^source-map-support$/ }),
    );

    return config;
  },
};

const configWithPlugins = withBaml()(nextConfig);

export default configWithPlugins;
