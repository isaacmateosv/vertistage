// Renders the bundled user manual. The Markdown ships inside the binary (trusted), and the HTML
// is still sanitized so the manual view can never execute script.

import DOMPurify from "dompurify";
import { marked } from "marked";

export interface ManualHeading {
  id: string;
  text: string;
  level: number;
}

const slug = (text: string) =>
  text
    .toLowerCase()
    .replace(/<[^>]+>/g, "")
    .replace(/[^\p{L}\p{N}]+/gu, "-")
    .replace(/^-+|-+$/g, "");

/**
 * Markdown → sanitized HTML with heading ids, plus the table of contents. External links are
 * rendered as plain text (they would navigate the app's webview away); with `inPageLinks`,
 * `#anchor` links are kept so long documents can cross-reference themselves.
 */
export function renderManual(
  markdown: string,
  { inPageLinks = false }: { inPageLinks?: boolean } = {},
): { html: string; headings: ManualHeading[] } {
  const headings: ManualHeading[] = [];
  const renderer = new marked.Renderer();
  renderer.heading = function ({ tokens, depth }) {
    const text = this.parser.parseInline(tokens);
    const id = slug(text);
    if (depth >= 2 && depth <= 3)
      headings.push({ id, text: text.replace(/<[^>]+>/g, ""), level: depth });
    return `<h${depth} id="${id}">${text}</h${depth}>`;
  };
  renderer.link = function ({ href, tokens }) {
    const text = this.parser.parseInline(tokens);
    if (inPageLinks && /^#[\w-]+$/.test(href)) return `<a href="${href}">${text}</a>`;
    return `<span>${text}</span>`;
  };
  const raw = marked.parse(markdown, { renderer, async: false, gfm: true });
  const html = DOMPurify.sanitize(raw, { USE_PROFILES: { html: true } });
  return { html, headings };
}
