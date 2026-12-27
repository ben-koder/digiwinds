// How the WebAssembly synth compares with the native one: the difference between renders of one
// take, and the time one 128-frame block takes. Run `npm run wasm` first.
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const take = join(root, 'testdata/fixtures/phrase.jsonl');
const sounds = ['ewi:dw-lyric-reed', 'ewi:dw-cinema-brass', 'flute', 'tenor-sax', 'waveguide:flute',
  'waveguide:clarinet', 'hybrid:dw-midnight-sax', 'hybrid:dw-gypsy-violin'];
const wasm = readFileSync(new URL('../public/digiwinds.wasm', import.meta.url));
const module = new WebAssembly.Module(wasm);

function instrument() {
  const x = new WebAssembly.Instance(module, {}).exports;
  const host = x.dw_new();
  x.dw_start(host, 48000);
  const command = (msg) => {
    const bytes = new TextEncoder().encode(JSON.stringify(msg));
    new Uint8Array(x.memory.buffer, x.dw_input(host, bytes.length), bytes.length).set(bytes);
    const length = x.dw_command(host, bytes.length);
    const reply = JSON.parse(new TextDecoder().decode(new Uint8Array(x.memory.buffer, x.dw_output(host), length)));
    if (reply.type === 'error') throw new Error(reply.message);
    return reply;
  };
  const channel = (get, frames) => new Float32Array(x.memory.buffer, get(host), frames);
  return { command, channel, x, host };
}

/** The samples of a WAV file, interleaved. */
function wav(path) {
  const file = readFileSync(path);
  const view = new DataView(file.buffer, file.byteOffset, file.length);
  let format, bits, data;
  for (let at = 12; at + 8 <= file.length; ) {
    const id = file.toString('ascii', at, at + 4);
    const size = view.getUint32(at + 4, true);
    if (id === 'fmt ') [format, bits] = [view.getUint16(at + 8, true), view.getUint16(at + 22, true)];
    if (id === 'data') data = { at: at + 8, size };
    at += 8 + size + (size & 1);
  }
  const bytes = bits / 8;
  return Array.from({ length: data.size / bytes }, (_, i) => {
    const p = data.at + i * bytes;
    if (format === 3) return view.getFloat32(p, true);
    if (bits === 16) return view.getInt16(p, true) / 32768;
    return ((view.getUint8(p) | (view.getUint8(p + 1) << 8) | (view.getInt8(p + 2) << 16)) / 8388608);
  });
}

const db = (x) => (x > 0 ? (20 * Math.log10(x)).toFixed(0) : '-inf');
const dir = mkdtempSync(join(tmpdir(), 'dw-measure-'));
const rows = [];
for (const sound of sounds) {
  const file = join(dir, `${sound.replace(':', '-')}.wav`);
  execFileSync('cargo', ['run', '--release', '-q', '-p', 'digiwinds-lab', '--', 'render', take,
    '--sound', sound, '--out', file], { cwd: root, stdio: ['ignore', 'ignore', 'inherit'] });
  const native = wav(file);

  const offline = instrument();
  const { frames } = offline.command({ type: 'render', take: readFileSync(take, 'utf8'), sound });
  const left = offline.channel(offline.x.dw_left, frames);
  const right = offline.channel(offline.x.dw_right, frames);
  let worst = 0;
  for (let i = 0; i < frames; i++) {
    worst = Math.max(worst, Math.abs(left[i] - native[2 * i]), Math.abs(right[i] - native[2 * i + 1]));
  }

  // One held note with full breath, block by block as in the AudioWorklet.
  const live = instrument();
  live.command({ type: 'instrument', id: sound });
  for (let i = 0; i < 400; i++) live.x.dw_render(live.host, 128);
  live.command({ type: 'midi', data: [0xb0, 2, 110] });
  live.command({ type: 'midi', data: [0x90, 62, 100] });
  const times = [];
  for (let i = 0; i < 4000; i++) {
    const start = performance.now();
    live.x.dw_render(live.host, 128);
    times.push(performance.now() - start);
  }
  times.sort((a, b) => a - b);
  const block = (128 / 48000) * 1000;
  const share = (ms) => `${((100 * ms) / block).toFixed(1)} %`;
  rows.push({
    sound,
    'frames native/wasm': `${native.length / 2}/${frames}`,
    'largest difference dB': db(worst),
    'load median': share(times[times.length >> 1]),
    'load 99.9 %': share(times[Math.floor(times.length * 0.999)]),
  });
}
console.table(rows);

// A parameter change prepares a new voice on the audio thread.
for (const [sound, key, base, step] of [['ewi:dw-lyric-reed', 'patch.play.amp_level', 100, 1], ['flute', 'gain', 0.9, 0.1],
  ['waveguide:flute', 'gain', 0.9, 0.1], ['hybrid:dw-gypsy-violin', 'spectral.gain', 0.9, 0.1]]) {
  const live = instrument();
  live.command({ type: 'design.open', id: sound });
  const times = [];
  for (let i = 0; i < 200; i++) {
    live.x.dw_render(live.host, 128);
    const start = performance.now();
    live.command({ type: 'design.set', values: { [key]: base + (i % 2) * step } });
    times.push(performance.now() - start);
    live.x.dw_render(live.host, 128);
    live.x.dw_state(live.host);
  }
  times.sort((a, b) => a - b);
  console.log(`change one value of ${sound}: median ${times[100].toFixed(2)} ms, worst ${times[199].toFixed(2)} ms`);
}
rmSync(dir, { recursive: true });
