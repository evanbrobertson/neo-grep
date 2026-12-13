// Fails when a fingerprinted font or texture is stale, missing or unused. `_headers` caches
// everything under /fonts/ and /assets/ for a year, so a file must change its name with its bytes.
// A name is `<stem>.<first 8 hex digits of the SHA-256>.<ext>`.
// Usage: node site/check-assets.mjs
import { createHash } from 'node:crypto';
import { readFileSync, readdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('./', import.meta.url));
const sources = ['index.html', '404.html', 'styles.css', 'app.js'].map((f) => [f, readFileSync(root + f, 'utf8')]);
const problems = [];

const referenced = new Set();
for (const [file, text] of sources) {
  for (const match of text.matchAll(/\/(?:fonts|assets)\/[\w.-]+/g)) {
    referenced.add(match[0].slice(1));
    try {
      readFileSync(root + match[0].slice(1));
    } catch {
      problems.push(`${file}: ${match[0]} does not exist`);
    }
  }
}

for (const dir of ['fonts', 'assets']) {
  for (const name of readdirSync(root + dir)) {
    if (name.startsWith('OFL-')) continue;
    const path = `${dir}/${name}`;
    const digest = createHash('sha256').update(readFileSync(root + path)).digest('hex').slice(0, 8);
    if (!name.includes(`.${digest}.`)) problems.push(`${path}: name does not carry its hash (expected .${digest}.)`);
    if (!referenced.has(path)) problems.push(`${path}: not referenced by any page or stylesheet`);
  }
}

if (problems.length > 0) {
  console.error(problems.join('\n'));
  process.exit(1);
}
console.log(`${referenced.size} fingerprinted files, all named after their content and all in use`);
