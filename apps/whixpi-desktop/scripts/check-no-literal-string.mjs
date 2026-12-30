#!/usr/bin/env node
/**
 * WHIXPI CI Guardrail:
 * 1. Fails if any .svelte component contains raw hardcoded UI text nodes or translatable attributes.
 * 2. Fails if any .svelte file contains {@html ...} outside comments (strict XSS prevention).
 * 3. Fails if index.html / CSS / TS / Svelte files reference external CDN/Google Fonts URLs.
 */
import fs from 'node:fs';
import path from 'node:path';

const root = path.resolve(import.meta.dirname, '..');
const srcDir = path.join(root, 'src');
const violations = [];

function walk(dir) {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...walk(full));
    } else {
      out.push(full);
    }
  }
  return out;
}

function stripComments(source) {
  return source
    .replace(/<!--[\s\S]*?-->/g, '')
    .replace(/\/\*[\s\S]*?\*\//g, '');
}

function stripNonTemplate(source) {
  return source
    .replace(/<script[\s\S]*?<\/script>/gi, '')
    .replace(/<style[\s\S]*?<\/style>/gi, '')
    .replace(/<!--[\s\S]*?-->/g, '');
}

/**
 * Parses Svelte template with quote and brace awareness so arrow functions (`=>`)
 * inside attribute expressions (`onclick={() => ...}`) do not prematurely close tags.
 */
function parseTemplateTokens(template) {
  const textNodes = [];
  const staticAttrs = [];
  let i = 0;
  let textStart = 0;

  const flushText = (end) => {
    if (end > textStart) {
      textNodes.push(template.slice(textStart, end));
    }
  };

  while (i < template.length) {
    const ch = template[i];

    // Svelte mustache expression `{ ... }` outside tags
    if (ch === '{') {
      flushText(i);
      let depth = 0;
      let quote = null;
      while (i < template.length) {
        const c = template[i];
        if (quote) {
          if (c === '\\') {
            i += 2;
            continue;
          }
          if (c === quote) quote = null;
        } else if (c === '"' || c === "'" || c === '`') {
          quote = c;
        } else if (c === '{') {
          depth++;
        } else if (c === '}') {
          depth--;
          if (depth === 0) {
            i++;
            break;
          }
        }
        i++;
      }
      textStart = i;
      continue;
    }

    // HTML / Svelte component tag `<...>`
    if (ch === '<' && (/[A-Za-z/!]/.test(template[i + 1] ?? ''))) {
      flushText(i);
      const tagStart = i;
      i++;
      let braceDepth = 0;
      let quote = null;
      while (i < template.length) {
        const c = template[i];
        if (quote) {
          if (c === '\\') {
            i += 2;
            continue;
          }
          if (c === quote) quote = null;
        } else if (c === '"' || c === "'" || c === '`') {
          quote = c;
        } else if (c === '{') {
          braceDepth++;
        } else if (c === '}') {
          if (braceDepth > 0) braceDepth--;
        } else if (c === '>' && braceDepth === 0) {
          i++;
          break;
        }
        i++;
      }
      const tag = template.slice(tagStart, i);
      const attrRegex = /\b(placeholder|title|aria-label|alt)\s*=\s*"([^"]+)"/gi;
      for (const match of tag.matchAll(attrRegex)) {
        staticAttrs.push({ name: match[1], value: match[2].trim() });
      }
      textStart = i;
      continue;
    }

    i++;
  }
  flushText(template.length);
  return { textNodes, staticAttrs };
}

function checkSvelteFile(filePath) {
  const rel = path.relative(root, filePath);
  const raw = fs.readFileSync(filePath, 'utf8');
  const withoutComments = stripComments(raw);

  if (/\{@html\b/.test(withoutComments)) {
    violations.push(`${rel}: forbidden {@html} usage (XSS risk)`);
  }

  if (/fonts\.googleapis\.com|fonts\.gstatic\.com|cdn\.jsdelivr\.net|unpkg\.com/i.test(withoutComments)) {
    violations.push(`${rel}: forbidden external CDN / Google Fonts reference`);
  }

  const template = stripNonTemplate(raw);
  const { textNodes, staticAttrs } = parseTemplateTokens(template);

  for (const attr of staticAttrs) {
    if (!attr.value || /^\{[\s\S]*\}$/.test(attr.value)) continue;
    if (/[A-Za-zÇĞİÖŞÜçğıöşü]{2,}/.test(attr.value)) {
      violations.push(`${rel}: hardcoded attribute ${attr.name}="${attr.value}"`);
    }
  }

  for (const node of textNodes) {
    const cleaned = node.replace(/&[a-z#0-9]+;/gi, '').trim();
    if (!cleaned) continue;
    if (/[A-Za-zÇĞİÖŞÜçğıöşü]{2,}/.test(cleaned)) {
      violations.push(`${rel}: bare UI text literal "${cleaned}"`);
    }
  }
}

for (const file of walk(srcDir)) {
  if (file.endsWith('.svelte')) {
    checkSvelteFile(file);
  } else if (file.endsWith('.css') || file.endsWith('.ts')) {
    const rel = path.relative(root, file);
    const raw = fs.readFileSync(file, 'utf8');
    if (/fonts\.googleapis\.com|fonts\.gstatic\.com|cdn\.jsdelivr\.net|unpkg\.com/i.test(raw)) {
      violations.push(`${rel}: forbidden external CDN / Google Fonts reference`);
    }
  }
}

const indexHtmlPath = path.join(root, 'index.html');
if (fs.existsSync(indexHtmlPath)) {
  const html = fs.readFileSync(indexHtmlPath, 'utf8');
  if (/https?:\/\//i.test(html)) {
    violations.push('index.html: forbidden external HTTP/HTTPS resource');
  }
}

if (violations.length > 0) {
  console.error('check-no-literal-string failed:');
  for (const v of violations) {
    console.error(`  - ${v}`);
  }
  process.exit(1);
}

console.log('check-no-literal-string: OK (0 literal UI strings, 0 @html, 0 external CDNs)');
