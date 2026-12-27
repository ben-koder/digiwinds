// The audio thread of the instrument in the page: the whole session and synth run here. Messages
// are UTF-8 bytes because this scope has no TextEncoder.

/** Blocks between two reports of changed state, about 70 ms. */
const REPORT_EVERY = 25;

class DigiWinds extends AudioWorkletProcessor {
  constructor(options) {
    super();
    const module = new WebAssembly.Module(options.processorOptions.wasm);
    this.wasm = new WebAssembly.Instance(module, {}).exports;
    this.host = this.wasm.dw_new();
    this.wasm.dw_start(this.host, sampleRate);
    this.blocks = 0;
    this.failed = false;
    this.port.onmessage = ({ data }) => this.guard(() => this.command(data));
    this.guard(() => this.report());
  }

  // A trap leaves the module unusable: report it once and fall silent.
  guard(work) {
    if (this.failed) return;
    try {
      work();
    } catch (error) {
      this.failed = true;
      this.port.postMessage({ fault: `The instrument stopped: ${error.message}` });
    }
  }

  command(bytes) {
    const at = this.wasm.dw_input(this.host, bytes.length);
    new Uint8Array(this.wasm.memory.buffer, at, bytes.length).set(bytes);
    const reply = this.output(this.wasm.dw_command(this.host, bytes.length));
    // State first: whoever gets the reply already has what the command did.
    this.report();
    this.send(reply);
  }

  report() {
    const length = this.wasm.dw_state(this.host);
    if (length) this.send(this.output(length));
  }

  output(length) {
    return new Uint8Array(this.wasm.memory.buffer, this.wasm.dw_output(this.host), length).slice();
  }

  send(bytes) {
    this.port.postMessage(bytes, [bytes.buffer]);
  }

  process(_inputs, outputs) {
    this.guard(() => {
      const [left, right] = outputs[0];
      this.wasm.dw_render(this.host, left.length);
      const buffer = this.wasm.memory.buffer;
      left.set(new Float32Array(buffer, this.wasm.dw_left(this.host), left.length));
      right?.set(new Float32Array(buffer, this.wasm.dw_right(this.host), right.length));
      if (++this.blocks >= REPORT_EVERY) {
        this.blocks = 0;
        this.report();
      }
    });
    return true;
  }
}

registerProcessor('digiwinds', DigiWinds);
