import { Service, signal } from '@angular/core';
import { Design } from './protocol';

export interface Note {
  start: number;
  end: number;
  midi: number;
  cents: number;
  levelDb: number;
  attackMs: number;
  noiseToToneDb: number;
  centroid: number;
  harmonicsDb: number[];
}

export interface Spectrogram {
  lowHz: number;
  highHz: number;
  secondsPerColumn: number;
  columns: number[][];
}

export interface Analysis {
  error?: string;
  seconds: number;
  notes: Note[];
  envelopeDb: number[];
  spectrogram: Spectrogram;
  peak?: number;
  problems?: string[];
  measures?: Record<string, number> | null;
}

export interface Rendered {
  analysis: Analysis;
  audio: Float32Array<ArrayBuffer>[];
}

export interface Request {
  document?: object;
  sound?: string;
  values?: Record<string, number>;
  take?: string;
  breath?: number;
  /** Report only whether the sound stays on its notes. */
  stability?: boolean;
}

/** Everything measured about how a sound plays. A value above its limit is a fault. */
export interface Card {
  sounds: { sound: string; cost: number; beyondLimit: string[]; worstNotes: object[] }[];
  lines: { what: string; unit: string; limit: number; values: (number | null)[] }[];
  range: [number, number];
  recordedNotes: number;
}

/** The values that turn a draft back into the sound it started from. */
export function undone(design: Design): Record<string, number> {
  const changed = design.parameters.filter((p) => p.value !== p.original);
  return Object.fromEntries(changed.map((p) => [p.key, p.original]));
}

const RATE = 48000;

/** One worker that renders and measures. */
export class Bench {
  private readonly worker = new Worker(new URL('studio.worker.js', document.baseURI));
  private readonly waiting = new Map<number, (data: any) => void>();
  private calls = 0;

  constructor() {
    this.worker.onmessage = ({ data }) => {
      this.waiting.get(data.id)?.(data);
      this.waiting.delete(data.id);
    };
  }

  call(message: Record<string, unknown>, transfer: Transferable[] = []): Promise<any> {
    const id = ++this.calls;
    return new Promise((resolve) => {
      this.waiting.set(id, resolve);
      this.worker.postMessage({ ...message, id }, transfer);
    });
  }

  async measure(request: Request): Promise<Rendered> {
    const { result, audio } = await this.call({ kind: 'measure', request });
    if (result.error) throw new Error(result.error);
    return { analysis: result, audio };
  }

  async card(request: Request, recording?: string): Promise<Card> {
    const { result } = await this.call({ kind: 'measure', request: { ...request, card: true, recording } });
    if (result.error) throw new Error(result.error);
    return result;
  }

  /** Takes in the recording to compare with, or forgets it if empty. The samples are given away. */
  async reference(samples: Float32Array<ArrayBuffer>): Promise<any> {
    return (await this.call({ kind: 'reference', samples, rate: RATE }, [samples.buffer])).result;
  }

  /** Ends it at once: what was asked for is never answered. */
  close(): void {
    this.worker.terminate();
    for (const done of this.waiting.values()) done({ result: { error: 'Stopped.' } });
    this.waiting.clear();
  }
}

/** Renders and measures. It holds no instrument state, only what was measured. */
@Service()
export class Studio {
  private bench?: Bench;
  private context?: AudioContext;
  private playing?: AudioBufferSourceNode;

  /** The recording compared with, and what was found in it. */
  readonly reference = signal<{ name: string; analysis: Analysis; audio: Float32Array<ArrayBuffer>[] } | undefined>(
    undefined,
  );

  /** The take that measurements play, if one was chosen. */
  readonly take = signal<{ name: string; text: string } | undefined>(undefined);

  measure(request: Request): Promise<Rendered> {
    return (this.bench ??= new Bench()).measure(request);
  }

  /** Further workers that know the same recording. Close them after use. */
  async more(count: number): Promise<Bench[]> {
    const benches = Array.from({ length: count }, () => new Bench());
    const recording = this.reference()?.audio[0];
    if (recording) await Promise.all(benches.map((b) => b.reference(recording.slice())));
    return benches;
  }

  /** One card for each, all at once: each takes some seconds. */
  async cards(requests: Request[]): Promise<Card[]> {
    const benches = await this.more(requests.length);
    try {
      const recording = this.reference()?.name;
      return await Promise.all(benches.map((bench, i) => bench.card(requests[i], recording)));
    } finally {
      benches.forEach((bench) => bench.close());
    }
  }

  /** Takes in a sound file of any format the browser can decode. */
  async load(file: ArrayBuffer, name: string): Promise<Analysis> {
    const decoded = await new OfflineAudioContext(1, 1, RATE).decodeAudioData(file);
    const mono = new Float32Array(decoded.length);
    for (let c = 0; c < decoded.numberOfChannels; c++) {
      decoded.getChannelData(c).forEach((v, i) => (mono[i] += v / decoded.numberOfChannels));
    }
    const result = await (this.bench ??= new Bench()).reference(mono.slice());
    if (result.error) {
      this.reference.set(undefined);
      throw new Error(result.error);
    }
    this.reference.set({ name, analysis: result, audio: [mono, mono] });
    return result;
  }

  async forget(): Promise<void> {
    this.reference.set(undefined);
    await this.bench?.reference(new Float32Array());
  }

  play(audio: Float32Array<ArrayBuffer>[]): void {
    this.context ??= new AudioContext();
    void this.context.resume();
    this.stop();
    const buffer = this.context.createBuffer(2, audio[0].length, RATE);
    audio.forEach((channel, i) => buffer.copyToChannel(channel, i));
    const source = this.context.createBufferSource();
    source.buffer = buffer;
    source.connect(this.context.destination);
    source.start();
    this.playing = source;
  }

  /** A stereo WAV file of 32-bit floats. */
  wav([left, right]: Float32Array<ArrayBuffer>[]): ArrayBuffer {
    const bytes = left.length * 8;
    const file = new ArrayBuffer(44 + bytes);
    const view = new DataView(file);
    const text = (at: number, s: string) => [...s].forEach((c, i) => view.setUint8(at + i, c.charCodeAt(0)));
    text(0, 'RIFF');
    view.setUint32(4, 36 + bytes, true);
    text(8, 'WAVEfmt ');
    view.setUint32(16, 16, true);
    view.setUint16(20, 3, true);
    view.setUint16(22, 2, true);
    view.setUint32(24, RATE, true);
    view.setUint32(28, RATE * 8, true);
    view.setUint16(32, 8, true);
    view.setUint16(34, 32, true);
    text(36, 'data');
    view.setUint32(40, bytes, true);
    const samples = new Float32Array(file, 44);
    for (let i = 0; i < left.length; i++) {
      samples[2 * i] = left[i];
      samples[2 * i + 1] = right[i];
    }
    return file;
  }

  stop(): void {
    this.playing?.stop();
    this.playing = undefined;
  }
}
