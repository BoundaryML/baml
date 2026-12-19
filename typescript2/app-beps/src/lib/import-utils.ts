export function stripFrontmatter(markdown: string): string {
  const frontmatterPattern = /^---\n[\s\S]*?\n---\n/;
  return markdown.replace(frontmatterPattern, "");
}

export function stripCommentsFromMarkdown(markdown: string): string {
  let result = markdown;

  const blockCommentsSectionPattern =
    /\n---\n\n<!-- block-comments -->[\s\S]*?<!-- \/block-comments -->\s*\n?/g;
  result = result.replace(blockCommentsSectionPattern, "\n");

  const blockCommentsSectionNoSeparator =
    /\n<!-- block-comments -->[\s\S]*?<!-- \/block-comments -->\s*\n?/g;
  result = result.replace(blockCommentsSectionNoSeparator, "\n");

  const commentsSectionPattern =
    /\n---\n\n<!-- comments -->[\s\S]*?<!-- \/comments -->\s*\n?/g;
  result = result.replace(commentsSectionPattern, "\n");

  const commentsSectionNoSeparator =
    /\n<!-- comments -->[\s\S]*?<!-- \/comments -->\s*\n?/g;
  result = result.replace(commentsSectionNoSeparator, "\n");

  const typeCommentPattern =
    /\n?\s*<!-- @\w+[^>]*-->[\s\S]*?<!-- \/@\w+ -->\s*\n?/g;
  result = result.replace(typeCommentPattern, "\n");

  result = result.replace(/\n{3,}/g, "\n\n");

  result = result.trimEnd() + "\n";

  return result;
}

export function cleanImportedMarkdown(markdown: string): string {
  return stripCommentsFromMarkdown(stripFrontmatter(markdown));
}

export interface ParsedReadme {
  content: string;
  extractedTitle?: string;
}

export interface ParsedPage {
  slug: string;
  title: string;
  content: string;
}

export function parseImportedReadme(markdown: string): ParsedReadme {
  const cleanContent = cleanImportedMarkdown(markdown);

  const titleMatch = cleanContent.match(/^#\s+(.+)$/m);
  const extractedTitle = titleMatch ? titleMatch[1].trim() : undefined;

  return {
    content: cleanContent,
    extractedTitle,
  };
}

export function parseImportedPage(
  markdown: string,
  filename: string
): ParsedPage {
  const cleanContent = cleanImportedMarkdown(markdown);

  const slug = filename.replace(/\.md$/i, "").toLowerCase();

  const titleMatch = cleanContent.match(/^#\s+(.+)$/m);
  const title = titleMatch
    ? titleMatch[1].trim()
    : slug.charAt(0).toUpperCase() + slug.slice(1);

  return {
    slug,
    title,
    content: cleanContent,
  };
}

export function isValidSlug(slug: string): boolean {
  return /^[a-z0-9]+(-[a-z0-9]+)*$/.test(slug);
}

export function sanitizeSlug(filename: string): string {
  return filename
    .replace(/\.md$/i, "")
    .toLowerCase()
    .replace(/[\s_]+/g, "-")
    .replace(/[^a-z0-9-]/g, "")
    .replace(/-+/g, "-")
    .replace(/^-|-$/g, "");
}

export function hasContent(content: string): boolean {
  return content.replace(/\s/g, "").length > 0;
}
