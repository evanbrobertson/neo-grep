// Fails when site/app.js holds a benchmark figure or a commit hash of its own. Every such value
// belongs in site/data.js, so a re-measure cannot leave the page showing two different numbers.
// Usage: node site/check-no-literals.mjs [path/to/app.js]
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const path = process.argv[2] ?? fileURLToPath(new URL('./app.js', import.meta.url));
const lines = readFileSync(path, 'utf8').split('\n');

// A decimal with a benchmark unit (`7.7 MiB`, `65.7%`) or with two decimals (`622.72`, `3.18×`).
// Version strings (`rg 16.0.0`) and CSS sizes (`0.78rem`) do not match. `1.00×` is the rg
// baseline of a speedup, not a measurement. Colour literals are dropped first.
const figure = /\b\d+\.\d+\s*(?:ms|MiB|KiB|GiB|MB|×|x|%)|\b\d+\.\d{2}\b/g;
// Seven to ten hex digits with a digit and a letter in them: a short commit hash.
const hash = /\b(?=[0-9a-f]*[0-9])(?=[0-9a-f]*[a-f])[0-9a-f]{7,10}\b/g;
// A bare decimal assigned to a statistic: `avgNeogRss: 7.7`.
const statistic = /\b(?:avg|total|geomean)\w*\s*:\s*\d+\.\d+/gi;

const found = [];
lines.forEach((line, index) => {
  const code = line.replace(/^\s*(?:\/\/|\/\*|\*).*$/, '').replace(/rgba?\([^)]*\)/g, '');
  for (const [kind, pattern] of [['figure', figure], ['commit hash', hash], ['statistic', statistic]]) {
    for (const match of code.matchAll(pattern)) {
      if (kind === 'figure' && /^1\.00(?:\s*×)?$/.test(match[0])) continue;
      found.push(`${path}:${index + 1}: ${kind} \`${match[0]}\` belongs in site/data.js`);
    }
  }
});

if (found.length > 0) {
  console.error(found.join('\n'));
  process.exit(1);
}
console.log(`${path}: no hard-coded figures`);
