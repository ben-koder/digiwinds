// Builds the Rust module and puts it where the app is served from.
import { execFileSync } from 'node:child_process';
import { copyFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const target = 'wasm32-unknown-unknown';
execFileSync('cargo', ['build', '--release', '--target', target, '-p', 'digiwinds-web'], {
  cwd: root,
  stdio: 'inherit',
});
const built = process.env.CARGO_TARGET_DIR ?? `${root}target`;
copyFileSync(
  `${built}/${target}/release/digiwinds_web.wasm`,
  fileURLToPath(new URL('../public/digiwinds.wasm', import.meta.url)),
);
