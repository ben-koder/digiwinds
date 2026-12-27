// The analysis bench in its own thread: its own instance of the module, so that measuring never
// disturbs the sound.

let studio;

async function load() {
  const { instance } = await WebAssembly.instantiateStreaming(fetch('digiwinds.wasm'), {});
  return { wasm: instance.exports, host: instance.exports.dw_new() };
}

function write({ wasm, host }, bytes) {
  const at = wasm.dw_input(host, bytes.length);
  new Uint8Array(wasm.memory.buffer, at, bytes.length).set(bytes);
  return bytes.length;
}

function read({ wasm, host }, length) {
  const bytes = new Uint8Array(wasm.memory.buffer, wasm.dw_output(host), length);
  return JSON.parse(new TextDecoder().decode(bytes));
}

onmessage = async ({ data }) => {
  const { id, kind } = data;
  try {
    studio ??= load();
    const it = await studio;
    const { wasm, host } = it;
    if (kind === 'reference') {
      const length = write(it, new Uint8Array(data.samples.buffer));
      postMessage({ id, result: read(it, wasm.dw_reference(host, length, data.rate)) });
      return;
    }
    const length = write(it, new TextEncoder().encode(JSON.stringify(data.request)));
    const result = read(it, wasm.dw_measure(host, length));
    if (result.error) {
      postMessage({ id, result });
      return;
    }
    const frames = wasm.dw_studio_frames(host);
    const channel = (at) => new Float32Array(wasm.memory.buffer, at, frames).slice();
    const audio = [channel(wasm.dw_studio_left(host)), channel(wasm.dw_studio_right(host))];
    postMessage({ id, result, audio }, audio.map((a) => a.buffer));
  } catch (error) {
    // A trap leaves the module unusable: start afresh next time.
    studio = undefined;
    postMessage({ id, result: { error: `The analysis stopped: ${error.message}` } });
  }
};
