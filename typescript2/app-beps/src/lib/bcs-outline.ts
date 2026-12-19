export type OutlinePage = { slug: string; title: string; parentSlug?: string; format: string };
export type OutlineEntry = OutlinePage & { depth: number };

export function flattenOutline(pages: OutlinePage[]): OutlineEntry[] {
  const children = new Map<string, OutlinePage[]>();
  for (const page of pages) {
    if (page.slug === "") continue;
    const parent = page.parentSlug ?? "";
    children.set(parent, [...(children.get(parent) ?? []), page]);
  }
  const main = pages.find((page) => page.slug === "");
  const result: OutlineEntry[] = main ? [{ ...main, depth: 0 }] : [];
  const visit = (slug: string, depth: number) => {
    for (const child of children.get(slug) ?? []) {
      result.push({ ...child, depth });
      visit(child.slug, depth + 1);
    }
  };
  visit("", 1);
  return result;
}

export function parentChoices(pages: OutlinePage[], slug?: string) {
  const inside = new Set<string>(slug ? [slug] : []);
  let grew = true;
  while (grew) {
    grew = false;
    for (const page of pages) {
      if (page.parentSlug && inside.has(page.parentSlug) && !inside.has(page.slug)) {
        inside.add(page.slug);
        grew = true;
      }
    }
  }
  return flattenOutline(pages)
    .filter((page) => page.slug !== "" && !inside.has(page.slug))
    .map((page) => ({ slug: page.slug, title: page.title, depth: page.depth - 1 }));
}

export type Heading = { id: string; text: string; depth: number };
export type Section = Heading & { children: Heading[] };

export function sections(headings: Heading[]): Section[] {
  const titles = headings.filter((each) => each.depth === 1);
  const rest = titles.length === 1 ? headings.filter((each) => each !== titles[0]) : headings;
  if (rest.length === 0) return [];
  const top = Math.min(...rest.map((each) => each.depth));
  const result: Section[] = [];
  for (const heading of rest) {
    if (heading.depth === top || result.length === 0) result.push({ ...heading, children: [] });
    else if (heading.depth === top + 1) result[result.length - 1].children.push(heading);
  }
  return result;
}

export function hasContents(headings: Heading[]): boolean {
  const list = sections(headings);
  return list.length > 1 || list.some((section) => section.children.length > 0);
}

export function sectionOf(headings: Heading[], id: string | null): string | null {
  if (!id) return null;
  const ids = new Set(sections(headings).map((section) => section.id));
  let current: string | null = null;
  for (const heading of headings) {
    if (ids.has(heading.id)) current = heading.id;
    if (heading.id === id) return current;
  }
  return null;
}
