import { Service, computed, inject, signal } from '@angular/core';
import { Instrument } from './instrument.service';
import { Design } from './protocol';
import { Analysis, Bench, Request, Studio } from './studio.service';

export const MAX_TRIALS = 100;
/** How long the player must rest before a sweep goes on. */
const REST_MS = 1000;

export interface Trial {
  /** 0 is the draft as it was. */
  index: number;
  /** The varied parameters with their values, also for the draft. */
  set: Record<string, number>;
  measures: Record<string, number>;
  problems: string[];
}

/** For people: 1200, 4.25, 0.031. */
export const readable = (value: number) =>
  value.toLocaleString('en', { maximumSignificantDigits: Math.abs(value) >= 100 ? 4 : 3, useGrouping: false });

export interface Measure {
  key: string;
  name: string;
  /** Lower is closer to the recording; the others only describe the sound. */
  compares: boolean;
}

/** `step`: smaller differences are no difference; as in `dw-lab sweep`. */
const COMPARED: (Measure & { step: number })[] = [
  { key: 'harmonicDistanceDb', name: 'Harmonic distance, dB', compares: true, step: 0.1 },
  { key: 'pitchErrorCents', name: 'Pitch error, cents', compares: true, step: 1 },
  { key: 'attackDifferenceMs', name: 'Attack difference, ms', compares: true, step: 5 },
];

const DESCRIBED: (Measure & { of: (a: Analysis) => number[] })[] = [
  { key: 'centroid', name: 'Brightness, harmonic', compares: false, of: (a) => a.notes.map((n) => n.centroid) },
  { key: 'attackMs', name: 'Attack, ms', compares: false, of: (a) => a.notes.map((n) => n.attackMs) },
  { key: 'noiseToToneDb', name: 'Noise to tone, dB', compares: false, of: (a) => a.notes.map((n) => n.noiseToToneDb) },
  { key: 'levelDb', name: 'Level, dB', compares: false, of: (a) => a.notes.map((n) => n.levelDb) },
];

function median(values: number[]): number | undefined {
  const sorted = values.filter(Number.isFinite).sort((a, b) => a - b);
  return sorted[Math.floor(sorted.length / 2)];
}

function measured(analysis: Analysis): Record<string, number> {
  const out: Record<string, number> = {};
  for (const { key } of COMPARED) {
    const value = analysis.measures?.[key];
    if (value !== undefined) out[key] = value;
  }
  for (const { key, of } of DESCRIBED) {
    const value = median(of(analysis));
    if (value !== undefined) out[key] = value;
  }
  return out;
}

/** Trials that no other trial beats on every comparison with the recording. */
function unbeaten(trials: Trial[]): Set<number> {
  const score = (t: Trial) => COMPARED.map((m) => Math.round(t.measures[m.key] / m.step));
  const ranked = trials.filter((t) => !t.problems.length && score(t).every(Number.isFinite));
  const beats = (a: number[], b: number[]) => a.every((v, i) => v <= b[i]) && a.some((v, i) => v < b[i]);
  return new Set(
    ranked.filter((t) => !ranked.some((other) => beats(score(other), score(t)))).map((t) => t.index),
  );
}

/** Every combination of the values, after the draft itself. */
function expand(vary: Record<string, number[]>, draft: Record<string, number>): Record<string, number>[] {
  let sets: Record<string, number>[] = [{}];
  for (const [key, values] of Object.entries(vary)) {
    sets = sets.flatMap((set) => values.map((value) => ({ ...set, [key]: value })));
  }
  return [draft, ...sets];
}

/** Renders and measures variants of the draft side by side, in workers. The draft is not touched. */
@Service()
export class Sweep {
  private readonly instrument = inject(Instrument);
  private readonly studio = inject(Studio);
  private benches: Bench[] = [];
  private request: Request = {};
  private run_ = 0;

  readonly trials = signal<Trial[]>([]);
  readonly of = signal(0);
  readonly state = signal<'idle' | 'running' | 'waiting'>('idle');
  /** The parameters varied, and the sound they belong to. */
  readonly varied = signal<string[]>([]);
  readonly source = signal('');
  readonly best = computed(() => unbeaten(this.trials()));

  readonly measures = computed<Measure[]>(() =>
    [...COMPARED, ...DESCRIBED].filter((m) => this.trials().some((t) => t.measures[m.key] !== undefined)),
  );

  private busyPlaying(): boolean {
    const settings = this.instrument.settings();
    return this.instrument.input()?.note != null || !!settings?.recording || !!settings?.playing;
  }

  /** Workers share the computer with the sound: they wait while someone plays. */
  private async rest(run: number): Promise<void> {
    let quietSince = this.busyPlaying() ? Infinity : 0;
    while (run === this.run_ && performance.now() - quietSince < REST_MS) {
      this.state.set('waiting');
      await new Promise((resolve) => setTimeout(resolve, 100));
      if (this.busyPlaying()) quietSince = Infinity;
      else if (quietSince === Infinity) quietSince = performance.now();
    }
    if (run === this.run_) this.state.set('running');
  }

  /** Resolves with all trials, or those that were done when it was stopped. */
  async run(design: Design, vary: Record<string, number[]>, request: Request = {}): Promise<Trial[]> {
    const known = new Map(design.parameters.map((p) => [p.key, p.value]));
    const keys = Object.keys(vary);
    if (!keys.length) throw new Error('Choose a parameter to vary.');
    for (const key of keys) {
      if (!known.has(key)) throw new Error(`There is no parameter ${key}.`);
      if (!vary[key].length || !vary[key].every(Number.isFinite)) throw new Error(`${key} needs numbers.`);
    }
    const sets = expand(vary, Object.fromEntries(keys.map((key) => [key, known.get(key)!])));
    if (sets.length > MAX_TRIALS) throw new Error(`${sets.length} trials are more than ${MAX_TRIALS}.`);
    this.stop();
    const run = this.run_;
    this.request = { ...request, document: design.document };
    this.varied.set(keys);
    this.source.set(design.original.id);
    this.trials.set([]);
    this.of.set(sets.length);
    this.state.set('running');
    // Half the processors, so that the page, the sound and other programs keep theirs.
    const workers = Math.min(4, sets.length, Math.max(1, Math.floor(navigator.hardwareConcurrency / 2)));
    try {
      const benches = await this.studio.more(workers);
      if (run !== this.run_) {
        benches.forEach((b) => b.close());
        return this.trials();
      }
      this.benches = benches;
      let next = 0;
      const work = async (bench: Bench): Promise<void> => {
        while (run === this.run_ && next < sets.length) {
          const index = next++;
          await this.rest(run);
          if (run !== this.run_) return;
          const trial: Trial = { index, set: sets[index], measures: {}, problems: [] };
          try {
            const { analysis } = await bench.measure({ ...this.request, values: { ...request.values, ...trial.set } });
            trial.measures = measured(analysis);
            trial.problems = analysis.problems ?? [];
          } catch (error) {
            trial.problems = [(error as Error).message];
          }
          if (run !== this.run_) return;
          this.trials.update((done) => [...done, trial].sort((a, b) => a.index - b.index));
        }
      };
      await Promise.all(benches.map(work));
      return this.trials();
    } finally {
      if (run === this.run_) this.stop();
    }
  }

  /** Keeps what is done. */
  stop(): void {
    this.run_++;
    this.benches.forEach((b) => b.close());
    this.benches = [];
    this.state.set('idle');
  }

  /** The sound of a trial again: rendering is repeatable, so nothing had to be kept. */
  async audio(trial: Trial): Promise<Float32Array<ArrayBuffer>[]> {
    const values = { ...this.request.values, ...trial.set };
    return (await this.studio.measure({ ...this.request, values })).audio;
  }

  /** The trials at one loudness, in an order the listener cannot know. Levels are only lowered. */
  async blind(trials: Trial[]): Promise<{ trial: Trial; audio: Float32Array<ArrayBuffer>[] }[]> {
    const copies = [];
    for (const trial of trials) {
      const audio = await this.audio(trial);
      const power = audio.flatMap((c) => c.reduce((sum, v) => sum + v * v, 0)).reduce((a, b) => a + b, 0);
      const level = Math.sqrt(power / (2 * audio[0].length || 1));
      if (level < 1e-5) throw new Error('One of these is silent.');
      copies.push({ trial, audio, level, order: Math.random() });
    }
    const quietest = Math.min(...copies.map((c) => c.level));
    copies.sort((a, b) => a.order - b.order);
    return copies.map(({ trial, audio, level }) => ({
      trial,
      audio: audio.map((channel) => channel.map((v) => (v * quietest) / level)),
    }));
  }
}
