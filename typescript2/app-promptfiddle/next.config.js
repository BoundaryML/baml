import { createRequire } from 'node:module';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { PHASE_DEVELOPMENT_SERVER } from 'next/constants.js';

const projectDir = path.dirname(fileURLToPath(import.meta.url));
const require = createRequire(import.meta.url);

try {
  const terserPath = require.resolve(
    'next/dist/build/webpack/plugins/terser-webpack-plugin/src/index.js',
  );
  const { TerserPlugin } = require(terserPath);
  const origOptimize = TerserPlugin.prototype.optimize;
  TerserPlugin.prototype.optimize = async function (
    compiler,
    compilation,
    assets,
    ...rest
  ) {
    for (const [name, info] of compilation.assetsInfo) {
      if (/worker/i.test(name) && /\.js$/i.test(name)) {
        compilation.assetsInfo.set(name, { ...info, minimized: true });
      }
    }
    return origOptimize.call(this, compiler, compilation, assets, ...rest);
  };
} catch (e) {
  console.warn('[next.config] Could not patch TerserPlugin:', e.message);
}

export default function nextConfig(phase) {
  return {
    distDir: phase === PHASE_DEVELOPMENT_SERVER ? '.next-dev' : '.next-build',
    experimental: {
      typedRoutes: true,
    },
    reactStrictMode: true,
    transpilePackages: ['pkg-editor', 'pkg-playground', 'pkg-proto'],
    webpack: (config, { webpack }) => {
      config.resolve = config.resolve || {};
      config.resolve.alias = {
        ...config.resolve.alias,
        'pkg-editor': path.resolve(projectDir, '../pkg-editor/src'),
        'pkg-playground': path.resolve(projectDir, '../pkg-playground/src'),
        'pkg-proto': path.resolve(projectDir, '../pkg-proto/src'),
      };

      config.experiments = {
        ...config.experiments,
        asyncWebAssembly: true,
      };

      config.module.rules.push({
        test: /\.baml$/,
        type: 'asset/source',
      });

      config.plugins.push(
        new webpack.NormalModuleReplacementPlugin(/^node:/, (resource) => {
          resource.request = resource.request.replace(/^node:/, '');
        }),
      );
      config.resolve.fallback = {
        ...config.resolve.fallback,
        zlib: false,
      };

      return config;
    },
  };
}
