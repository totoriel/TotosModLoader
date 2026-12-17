// Collects the licenses of the packages bundled into code-editor.js (all MIT).
import { readdirSync, readFileSync, existsSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const out = [];
for (const scope of ['@codemirror', '@lezer', '@marijn']) {
  const dir = join('node_modules', scope);
  if (!existsSync(dir)) continue;
  for (const name of readdirSync(dir).sort()) {
    const file = ['LICENSE', 'LICENSE.md', 'LICENSE.txt'].map((f) => join(dir, name, f)).find(existsSync);
    if (file) out.push(`${scope}/${name}\n${'-'.repeat(40)}\n${readFileSync(file, 'utf8').trim()}\n`);
  }
}
for (const name of ['crelt', 'style-mod', 'w3c-keyname']) {
  const file = join('node_modules', name, 'LICENSE');
  if (existsSync(file)) out.push(`${name}\n${'-'.repeat(40)}\n${readFileSync(file, 'utf8').trim()}\n`);
}
writeFileSync('../public/editor/THIRD-PARTY-LICENSES.txt', out.join('\n'));
console.log(`wrote licenses for ${out.length} packages`);
