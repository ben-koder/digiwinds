/** The exports of the `digiwinds-web` module that the main thread uses. */
export interface Exports {
  memory: WebAssembly.Memory;
  dw_new(): number;
  dw_input(host: number, len: number): number;
  dw_output(host: number): number;
  dw_term_resize(host: number, cols: number, rows: number): void;
  dw_term_state(host: number, len: number): void;
  dw_term_key(host: number, len: number, ctrl: boolean): number;
  dw_term_pointer(host: number, len: number, col: number, row: number): number;
  dw_term_frame(host: number): number;
}

let bytes: Promise<ArrayBuffer> | undefined;

/** The module's bytes, fetched once. */
export function wasmBytes(): Promise<ArrayBuffer> {
  bytes ??= fetch(new URL('digiwinds.wasm', document.baseURI)).then((response) => {
    if (!response.ok) throw new Error('digiwinds.wasm is missing: run `npm run wasm`');
    return response.arrayBuffer();
  });
  return bytes;
}
