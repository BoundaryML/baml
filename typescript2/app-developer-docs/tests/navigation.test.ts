import assert from 'node:assert/strict';
import { access, readFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import test from 'node:test';

import {
  type DocumentationLink,
  documentationNavigation,
  documentationPages,
  primaryNavigation,
  searchablePages,
} from '../lib/navigation.ts';
import createNextConfig from '../next.config.ts';

test('the legacy changelog route redirects to website-owned release notes', async () => {
  const redirects = await createNextConfig(
    'phase-production-build',
  ).redirects?.();

  assert.deepEqual(redirects, [
    {
      destination: 'https://boundaryml.com/blog?tags=release',
      permanent: true,
      source: '/changelog',
    },
  ]);
});

test('every shell navigation destination has a concrete static route', async () => {
  const hrefs = new Set([
    '/',
    ...primaryNavigation.map((item) => item.href),
    ...documentationPages.map((item) => item.href),
    ...searchablePages.map((item) => item.href),
  ]);

  for (const href of hrefs) {
    assert.match(href, /^\/[a-z0-9/-]*$/);
    const pagePath = href === '/' ? 'app/page.tsx' : `app${href}/page.tsx`;
    await access(resolve(process.cwd(), pagePath));
  }
});

test('navigation says Cloud while product content keeps the official name', async () => {
  const primaryCloud = primaryNavigation.find((item) => item.href === '/bcs');
  const sidebarCloud = searchablePages.find((item) => item.href === '/bcs');
  const cloudPage = await readFile(
    resolve(process.cwd(), 'content/bcs/index.mdx'),
    'utf8',
  );

  assert.equal(primaryCloud?.label, 'Cloud');
  assert.equal(sidebarCloud?.label, 'Cloud');
  assert.match(cloudPage, /title: Boundary Cloud Services/);
});

test('nested navigation preserves canonical path ancestry and unique routes', () => {
  const hrefs = new Set<string>();

  const visit = (links: DocumentationLink[], parentHref?: string) => {
    for (const link of links) {
      assert.ok(
        !hrefs.has(link.href),
        `Duplicate navigation route: ${link.href}`,
      );
      hrefs.add(link.href);
      if (parentHref) assert.ok(link.href.startsWith(`${parentHref}/`));
      visit(link.children ?? [], link.href);
    }
  };

  for (const group of documentationNavigation) visit(group.links);

  assert.deepEqual(
    [...hrefs],
    documentationPages.slice(1).map((page) => page.href),
  );
  assert.deepEqual(
    [...hrefs],
    searchablePages.map((page) => page.href),
  );
});
