import { Service, computed, effect, inject, signal, untracked } from '@angular/core';
import { Instrument } from './instrument.service';
import { SettingId, Trigger } from './protocol';

/** What is kept in this browser for the instrument in the page; `dw-sound` keeps its own. */
const KEPT = 'presets';

/** The presets, and what can be done with them. They live in the backend, like everything. */
@Service()
export class PresetBook {
  private readonly instrument = inject(Instrument);
  /** The presets of the page's instrument are the kept ones by now. */
  private readonly restored = signal(false);

  readonly state = this.instrument.presets;
  readonly list = computed(() => this.state()?.presets ?? []);
  /** The one used last. */
  readonly current = computed(() => {
    const id = this.instrument.preset()?.id;
    return this.list().find((preset) => preset.id === id);
  });
  readonly changed = computed(() => !!this.instrument.preset()?.changed);

  constructor() {
    effect(() => {
      const page = this.instrument.link() === 'page';
      untracked(() => (page ? void this.restore() : this.restored.set(false)));
    });
    effect(() => {
      const state = this.state();
      if (this.restored() && state) localStorage.setItem(KEPT, JSON.stringify(state));
    });
  }

  private async restore(): Promise<void> {
    const kept = localStorage.getItem(KEPT);
    try {
      if (kept) await this.instrument.request({ type: 'presets.load', document: JSON.parse(kept) });
    } catch {
      // Kept by another version, or damaged: the page has told why, and starts with its own.
    }
    this.restored.set(this.instrument.link() === 'page');
  }

  use(id: string): void {
    this.instrument.resume();
    this.instrument.send({ type: 'preset.use', id });
  }

  /** The preset with this digit on its key. */
  press(digit: number): void {
    const preset = this.list().find((p) => p.key === digit);
    if (preset) this.use(preset.id);
  }

  step(forward: boolean): void {
    this.instrument.resume();
    this.instrument.send({ type: forward ? 'preset.next' : 'preset.previous' });
  }

  /** A new preset of what is set now; answers its id. */
  async capture(): Promise<string | undefined> {
    return this.instrument.request({ type: 'preset.capture' }).then(
      (id) => id as string,
      () => undefined,
    );
  }

  /** What the preset holds becomes what is set now. */
  update(id: string): void {
    this.instrument.send({ type: 'preset.update', id });
  }

  keep(id: string, setting: SettingId, on: boolean): void {
    this.instrument.send({ type: 'preset.keep', id, setting, on });
  }

  edit(id: string, values: { name?: string; key?: number | null; midi?: Trigger | null }): void {
    this.instrument.send({ type: 'preset.edit', id, values });
  }

  /** Forgets the MIDI message that goes to the next or previous preset. */
  clearStep(forward: boolean): void {
    this.instrument.send({ type: 'preset.step', forward, midi: null });
  }

  /** The next button or pedal pressed belongs to this one; the same again calls it off. */
  learn(what: string): void {
    this.instrument.send({ type: 'preset.learn', id: this.state()?.learning === what ? null : what });
  }

  move(id: string, to: number): void {
    this.instrument.send({ type: 'preset.move', id, to });
  }

  remove(id: string): void {
    this.instrument.send({ type: 'preset.remove', id });
  }

  restoreRemoved(): void {
    this.instrument.send({ type: 'preset.restore' });
  }

  /** Takes the presets of a file in place of those here. */
  loadText(text: string, name: string): void {
    try {
      this.instrument.send({ type: 'presets.load', document: JSON.parse(text) });
    } catch {
      this.instrument.tell(`${name} is not a file of presets.`, true);
    }
  }

  /** As a file for another machine: without what is only for the eye. */
  file(): string {
    const { version, presets, next, previous } = this.state() ?? { version: 1, presets: [], next: null, previous: null };
    const plain = presets.map(({ id, name, key, midi, settings }) => ({ id, name, key, midi, settings }));
    return `${JSON.stringify({ version, presets: plain, next, previous }, null, 2)}\n`;
  }
}
