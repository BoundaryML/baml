import 'dotenv/config';
import assert from 'node:assert';
import { pathToFileURL } from 'node:url';
import cors from 'cors';
import express from 'express';
import { createProxyMiddleware } from 'http-proxy-middleware';

export function buildApiKeyInjectionAllowed(env = process.env) {
  const providers = [
    ['https://api.openai.com', 'Authorization', 'OPENAI_API_KEY', (k) => `Bearer ${k}`],
    ['https://api.anthropic.com', 'x-api-key', 'ANTHROPIC_API_KEY', (k) => k],
    ['https://ai-gateway.vercel.sh', 'Authorization', 'AI_GATEWAY_API_KEY', (k) => `Bearer ${k}`],
  ];

  const allowed = {};
  for (const [url, header, envVar, format] of providers) {
    assert(
      url === new URL(url).origin && new URL(url).protocol === 'https:',
      `Keys of API_KEY_INJECTION_ALLOWED must be HTTPS origins for model providers, got ${url}`,
    );
    const key = env[envVar];
    assert(key, `Missing required environment variable ${envVar} (needed to inject keys for ${url})`);
    allowed[url] = { [header]: format(key) };
  }

  return allowed;
}

export const PROXY_TOKEN_HEADER = 'proxy_promptfiddle_com_token';

export function buildApp({
  apiKeyInjectionAllowed = buildApiKeyInjectionAllowed(),
  logger = console,
} = {}) {
  const app = express();

  app.use(cors());

  app.use((req, res, next) => {
    const expectedToken = process.env.PROXY_PROMPTFIDDLE_COM_TOKEN;
    if (!expectedToken) {
      logger.error('PROXY_PROMPTFIDDLE_COM_TOKEN must be set, failing request');
      res.status(403).json({ error: 'forbidden' });
      return;
    }
    if (req.headers[PROXY_TOKEN_HEADER] !== expectedToken) {
      res.status(403).json({ error: 'forbidden' });
      return;
    }
    delete req.headers[PROXY_TOKEN_HEADER];
    next();
  });

  app.use(
    createProxyMiddleware({
      changeOrigin: true,
      followRedirects: true,
      pathRewrite: (path, req) => {
        if (path.endsWith('/')) {
          return path.slice(0, -1);
        }
        return path;
      },
      router: (req) => {
        const originalUrl = req.headers['baml-original-url'];

        if (typeof originalUrl === 'string') {
          return originalUrl;
        } else {
          throw new Error('baml-original-url header is missing or invalid');
        }
      },
      logger,
      on: {
        proxyReq: (proxyReq, req, res) => {
          try {
            const bamlOriginalUrl = req.headers['baml-original-url'];
            if (bamlOriginalUrl === undefined) {
              return;
            }
            const proxyOrigin = new URL(bamlOriginalUrl).origin;
            const headers = apiKeyInjectionAllowed[proxyOrigin];
            if (headers === undefined) {
              return;
            }
            for (const [header, value] of Object.entries(headers)) {
              proxyReq.setHeader(header, value);
            }
            proxyReq.removeHeader('origin');
            logger.log(`Forwarding request for ${bamlOriginalUrl}`);
          } catch (err) {
            logger.log('baml-original-url is not parsable', err);
          }
        },
        proxyRes: (proxyRes, req, res) => {
          proxyRes.headers['Access-Control-Allow-Origin'] = '*';
        },
        error: (error) => {
          logger.error('proxy error:', error);
        },
      },
    }),
  );

  return app;
}

const isMain = process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;
if (isMain) {
  buildApp().listen(3000, () => {
    console.log('Server is listening on port 3000');
  });
}
