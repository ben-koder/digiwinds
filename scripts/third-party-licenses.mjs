// Writes the licence notices of the Rust crates that a build contains, for distribution with it.
//   node scripts/third-party-licenses.mjs <rust target> [cargo features…] > THIRD-PARTY-LICENSES.txt
import { execFileSync } from 'node:child_process';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const [target, ...features] = process.argv.slice(2);
if (!target) throw new Error('usage: third-party-licenses.mjs <rust target> [features…]');
const args = ['metadata', '--format-version', '1', '--locked', '--filter-platform', target];
if (features.length) args.push('--features', features.join(','));
const root = fileURLToPath(new URL('..', import.meta.url));
const metadata = JSON.parse(execFileSync('cargo', args, { cwd: root, maxBuffer: 1 << 28 }));

// Follow the normal dependencies only: build tools and test helpers are not shipped.
const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
const own = new Set(metadata.workspace_members);
const shipped = new Set();
const queue = [...own];
while (queue.length) {
  for (const dep of nodes.get(queue.pop()).deps) {
    if (shipped.has(dep.pkg) || !dep.dep_kinds.some((k) => k.kind === null)) continue;
    shipped.add(dep.pkg);
    queue.push(dep.pkg);
  }
}

const packages = metadata.packages
  .filter((p) => shipped.has(p.id) && !own.has(p.id))
  .sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));
// Crates often share a licence text word for word: print each once, with the crates it covers.
const texts = new Map();
for (const p of packages) {
  const folder = dirname(p.manifest_path);
  for (const file of readdirSync(folder).filter((f) => /^(licen[cs]e|copying|notice|unlicense)/i.test(f)).sort()) {
    let text;
    try {
      text = readFileSync(join(folder, file), 'utf8').replace(/\r\n/g, '\n').trim();
    } catch {
      continue; // a folder of licence files
    }
    texts.set(text, (texts.get(text) ?? new Set()).add(`${p.name} ${p.version}`));
  }
}

const out = ['Third-party Rust crates in this build of DigiWinds', ''];
for (const p of packages) {
  out.push(`${p.name} ${p.version}: ${p.license ?? 'see its licence file'}${p.repository ? `, ${p.repository}` : ''}`);
}
for (const [text, crates] of texts) {
  out.push('', '='.repeat(78), [...crates].join(', '), '='.repeat(78), '', text);
}
process.stdout.write(out.join('\n') + '\n');
