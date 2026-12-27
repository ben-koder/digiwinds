import { Exports, wasmBytes } from './wasm';
import { Command } from './protocol';

export interface Frame {
  cols: number;
  rows: number;
  /** Runs of `[text, fg, bg, style]`. */
  lines: [string, string, string, number][][];
}

/** The keyboard console of `dw-sound`, running here as one more client. */
export class Terminal {
  private constructor(
    private readonly wasm: Exports,
    private readonly host: number,
  ) {}

  static async load(): Promise<Terminal> {
    const { instance } = await WebAssembly.instantiate(await wasmBytes(), {});
    const wasm = instance.exports as unknown as Exports;
    return new Terminal(wasm, wasm.dw_new());
  }

  private write(text: string): number {
    const bytes = new TextEncoder().encode(text);
    const at = this.wasm.dw_input(this.host, bytes.length);
    new Uint8Array(this.wasm.memory.buffer, at, bytes.length).set(bytes);
    return bytes.length;
  }

  private read<T>(length: number): T {
    const at = this.wasm.dw_output(this.host);
    const bytes = new Uint8Array(this.wasm.memory.buffer, at, length);
    return JSON.parse(new TextDecoder().decode(bytes)) as T;
  }

  resize(cols: number, rows: number): void {
    this.wasm.dw_term_resize(this.host, cols, rows);
  }

  state(message: object): void {
    this.wasm.dw_term_state(this.host, this.write(JSON.stringify(message)));
  }

  key(name: string, ctrl: boolean): Command[] {
    return this.read(this.wasm.dw_term_key(this.host, this.write(name), ctrl));
  }

  pointer(kind: 'press' | 'drag' | 'up' | 'down', col: number, row: number): Command[] {
    return this.read(this.wasm.dw_term_pointer(this.host, this.write(kind), col, row));
  }

  frame(): Frame {
    return this.read(this.wasm.dw_term_frame(this.host));
  }
}
