import Anser from 'anser';
import type React from 'react';

const getLinks = (text: string) => {
  const txt = text.replace(
    /[^<>\s]+\.log\b/gm,
    (str) => `<a href="vscode://file/${str}">${str}</a>`,
  );
  const urlRegex =
    /(<span class="ansi-(?:[^"]+)">)(https?:\/\/[^\s<]+)(<\/span>)/g;
  return txt.replace(urlRegex, (match, startTag, url, endTag) => {
    return `${startTag}<a href="${url}" target="_blank" rel="noopener noreferrer">${url}</a>${endTag}`;
  });
};

const AnsiText: React.FC<{ text: string; className: string }> = ({
  text,
  className,
}) => {
  const html = Anser.ansiToHtml(Anser.escapeForHtml(text), {
    use_classes: true,
  });

  return (
    <pre
      className={className}
      // biome-ignore lint/security/noDangerouslySetInnerHtml: ANSI escape codes are escaped and converted to HTML
      dangerouslySetInnerHTML={{ __html: getLinks(html) }}
    />
  );
};

export default AnsiText;
