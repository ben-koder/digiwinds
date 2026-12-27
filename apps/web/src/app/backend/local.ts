import { Backend, Command, Message } from '../protocol';
import { wasmBytes } from '../wasm';

/** The instrument in this page: the session and synth run in an AudioWorklet. */
export class LocalBackend implements Backend {
  private context?: AudioContext;
  private node?: AudioWorkletNode;

  async connect(message: (m: Message) => void, lost: (why: string) => void): Promise<void> {
    if (!('AudioWorkletNode' in window) || !window.isSecureContext) {
      throw new Error('Sound in the page needs HTTPS or localhost. Connect to dw-sound instead.');
    }
    const wasm = await wasmBytes();
    const context = new AudioContext({ latencyHint: 'interactive' });
    this.context = context;
    await context.audioWorklet.addModule(new URL('engine.worklet.js', document.baseURI));
    const node = new AudioWorkletNode(context, 'digiwinds', {
      numberOfInputs: 0,
      outputChannelCount: [2],
      processorOptions: { wasm },
    });
    const decoder = new TextDecoder();
    node.port.onmessage = ({ data }: MessageEvent<Uint8Array | { fault: string }>) => {
      if ('fault' in data) lost(data.fault);
      else message(JSON.parse(decoder.decode(data)) as Message);
    };
    node.connect(context.destination);
    this.node = node;
  }

  send(command: Command): void {
    this.node?.port.postMessage(new TextEncoder().encode(JSON.stringify(command)));
  }

  resume(): void {
    if (this.context?.state === 'suspended') void this.context.resume();
  }

  close(): void {
    this.node?.disconnect();
    void this.context?.close();
  }
}
