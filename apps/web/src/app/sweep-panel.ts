import { Component, computed, inject, input, linkedSignal, signal } from '@angular/core';
import { Instrument } from './instrument.service';
import { Design, Parameter } from './protocol';
import { Point, Scatter } from './scatter';
import { Studio } from './studio.service';
import { MAX_TRIALS, Sweep, Trial, readable } from './sweep.service';

interface Range {
  key: string;
  from: number;
  to: number;
  steps: number;
}

const round = (value: number) => Number(value.toPrecision(4));

/** Around the value of the draft: half to double, or a quarter of the range each way. */
function around(p: Parameter): Range {
  const log = p.log && p.min > 0;
  const reach = (p.max - p.min) / 4;
  const [from, to] = log ? [p.value / 2, p.value * 2] : [p.value - reach, p.value + reach];
  const within = (v: number) => round(Math.min(p.max, Math.max(p.min, v)));
  return { key: p.key, from: within(from), to: within(to), steps: 5 };
}

/** Values between the ends, evenly spaced as the parameter is heard. */
function values(range: Range, p: Parameter): number[] {
  const { from, to, steps } = range;
  const log = p.log && from > 0 && to > 0;
  const at = (i: number) => {
    const share = steps > 1 ? i / (steps - 1) : 0;
    const value = log ? from * (to / from) ** share : from + share * (to - from);
    return p.integer ? Math.round(value) : round(value);
  };
  return [...new Set(Array.from({ length: steps }, (_, i) => at(i)))];
}

/** Vary one or two parameters of the draft, see the trade-offs, listen blind, keep the best. */
@Component({
  selector: 'dw-sweep',
  host: { class: 'panel' },
  imports: [Scatter],
  template: `
      <h2>Compare variants</h2>
      <p class="hint">Renders the draft with other values of one or two parameters, to pick the best by measure or blind by ear.</p>
        @for (range of ranges(); track $index; let i = $index) {
          <fieldset class="row fields">
            <label class="field">
              {{ i ? 'And' : 'Vary' }}
              <select (change)="choose(i, $any($event.target).value)">
                <option value="" [selected]="!range.key">{{ i ? 'nothing else' : 'choose a parameter' }}</option>
                @for (group of groups(); track group.name) {
                  <optgroup [label]="group.name">
                    @for (p of group.parameters; track p.key) {
                      <option [value]="p.key" [selected]="p.key === range.key">{{ name(p.key) }}</option>
                    }
                  </optgroup>
                }
              </select>
            </label>
            @if (range.key) {
              <label class="field">From <input type="number" step="any" [value]="range.from" (change)="edit(i, { from: +$any($event.target).value })" /></label>
              <label class="field">To <input type="number" step="any" [value]="range.to" (change)="edit(i, { to: +$any($event.target).value })" /></label>
              <label class="field">Values <input type="number" min="2" max="20" [value]="range.steps" (change)="edit(i, { steps: +$any($event.target).value })" /></label>
              <span class="hint">now {{ readable(parameter(range.key)?.value ?? 0) }} {{ parameter(range.key)?.unit }}</span>
            }
          </fieldset>
        }
        <div class="row">
          @if (sweep.state() === 'idle') {
            <button class="primary" [disabled]="!count() || count() > max" (click)="run()">Render {{ count() || '' }} variants</button>
          } @else {
            <button (click)="sweep.stop()">Stop</button>
            <progress [max]="sweep.of()" [value]="sweep.trials().length"></progress>
          }
          <span class="hint" role="status">{{ status() }}</span>
        </div>
        @if (error()) {
          <p class="error" role="alert">{{ error() }}</p>
        }
        @if (shown().length) {
          <div class="row fields">
            <label class="field">
              Across
              <select (change)="across.set($any($event.target).value)">
                @for (a of axes(); track a.key) {
                  <option [value]="a.key" [selected]="a.key === across()">{{ a.name }}</option>
                }
              </select>
            </label>
            <label class="field">
              Up
              <select (change)="up.set($any($event.target).value)">
                @for (a of axes(); track a.key) {
                  <option [value]="a.key" [selected]="a.key === up()">{{ a.name }}</option>
                }
              </select>
            </label>
          </div>
          <dw-scatter
            [points]="points()"
            [xLabel]="label(across())"
            [yLabel]="label(up())"
            [selected]="selected()"
            (picked)="selected.set($event)"
          />
          @if (chosen(); as trial) {
            <div class="row">
              <b>{{ title(trial) }}</b>
              <button [disabled]="busy()" (click)="play(trial)">Play</button>
              <button (click)="studio.stop()">Stop</button>
              <button (click)="keep(trial)">Use in the draft</button>
            </div>
          }
          <div class="scroll">
            <table>
              <caption>Tick two or more to listen without knowing which is which.</caption>
              <thead>
                <tr>
                  <th></th>
                  <th></th>
                  @for (key of sweep.varied(); track key) {
                    <th>{{ name(key) }}</th>
                  }
                  @for (m of sweep.measures(); track m.key) {
                    <th>{{ m.name }}</th>
                  }
                  <th></th>
                </tr>
              </thead>
              <tbody>
                @for (trial of shown(); track trial.index) {
                  <tr [class.selected]="trial.index === selected()">
                    <td>
                      <input
                        type="checkbox"
                        [attr.aria-label]="'Listen blind to ' + title(trial)"
                        [checked]="ticked().has(trial.index)"
                        (change)="tick(trial.index)"
                      />
                    </td>
                    <td><button class="pick" (click)="selected.set(trial.index)">{{ trial.index || 'Draft' }}</button></td>
                    @for (key of sweep.varied(); track key) {
                      <td>{{ readable(trial.set[key]) }}</td>
                    }
                    @for (m of sweep.measures(); track m.key) {
                      <td>{{ trial.measures[m.key]?.toFixed(1) ?? '–' }}</td>
                    }
                    <td>
                      @if (sweep.best().has(trial.index)) {
                        ● not beaten
                      }
                      {{ trial.problems.join('; ') }}
                    </td>
                  </tr>
                }
              </tbody>
            </table>
          </div>
          <div class="row">
            <button [disabled]="ticked().size < 2 || busy()" (click)="listen()">Listen blind{{ ticked().size > 1 ? ' to ' + ticked().size : '' }}</button>
            @if (copies().length) {
              <button (click)="studio.stop()">Stop</button>
              @if (!favourite()) {
                <button (click)="reveal.set(true)">Give up and show</button>
              }
            }
          </div>
          @if (copies().length) {
            <ul class="list">
              @for (copy of copies(); track copy.letter) {
                <li>
                  <button (click)="studio.play(copy.audio)">Play {{ copy.letter }}</button>
                  @if (known()) {
                    <span>{{ title(copy.trial) }}</span>
                    @if (favourite() === copy.letter) {
                      <b>your choice</b>
                    }
                    <button (click)="keep(copy.trial)">Use in the draft</button>
                  } @else {
                    <button (click)="favourite.set(copy.letter)">{{ copy.letter }} is the best</button>
                  }
                </li>
              }
            </ul>
          }
        }
  `,
  styles: `
    fieldset input {
      width: 6rem;
    }

    fieldset .hint {
      align-self: center;
    }

    select {
      max-width: 18rem;
    }

    progress {
      width: 12rem;
    }

    .scroll {
      max-height: 22rem;
      overflow: auto;
    }

    .selected {
      background: var(--raised);
    }

    .pick {
      min-height: 0;
      border: 0;
      background: none;
      padding: 0;
      text-decoration: underline;
    }
  `,
})
export class SweepPanel {
  private readonly instrument = inject(Instrument);
  protected readonly studio = inject(Studio);
  protected readonly sweep = inject(Sweep);

  readonly design = input.required<Design>();
  readonly breath = input(90);

  protected readonly max = MAX_TRIALS;
  protected readonly readable = readable;
  protected readonly busy = signal(false);
  protected readonly error = signal('');

  private readonly none: Range = { key: '', from: 0, to: 0, steps: 5 };
  /** Another sound has other parameters. */
  protected readonly ranges = linkedSignal<string, Range[]>({
    source: () => this.design().original.id,
    computation: () => [this.none, this.none],
  });

  protected readonly groups = computed(() => {
    const groups = new Map<string, Parameter[]>();
    for (const p of this.design().parameters) groups.set(p.group, [...(groups.get(p.group) ?? []), p]);
    return [...groups].map(([name, parameters]) => ({ name, parameters }));
  });

  private readonly vary = computed(() => {
    const chosen = this.ranges().filter((r) => r.key);
    return Object.fromEntries(chosen.map((r) => [r.key, values(r, this.parameter(r.key)!)]));
  });

  protected readonly count = computed(() => {
    const lengths = Object.values(this.vary()).map((v) => v.length);
    return lengths.length ? lengths.reduce((a, b) => a * b, 1) + 1 : 0;
  });

  protected readonly status = computed(() => {
    if (this.sweep.state() === 'waiting') return 'Waits while you play.';
    if (this.sweep.state() === 'running') return `${this.sweep.trials().length} of ${this.sweep.of()}`;
    if (this.count() > MAX_TRIALS) return `${this.count()} variants are more than ${MAX_TRIALS}.`;
    if (this.count()) return 'The draft is one of them.';
    return '';
  });

  /** Results stay for the sound they were made of. */
  protected readonly shown = computed(() =>
    this.sweep.source() === this.design().original.id ? this.sweep.trials() : [],
  );

  protected readonly axes = computed(() => [
    ...this.sweep.varied().map((key) => ({ key: `set:${key}`, name: this.name(key) })),
    ...this.sweep.measures().map((m) => ({ key: m.key, name: m.name })),
  ]);

  private readonly fresh = computed(() => ({
    varied: this.sweep.varied(),
    compares: this.sweep.measures().some((m) => m.compares),
  }), { equal: (a, b) => a.varied === b.varied && a.compares === b.compares });

  /** One parameter: a measure over its values. Two: one measure against another. */
  protected readonly across = linkedSignal(() => {
    const { varied, compares } = this.fresh();
    return varied.length === 1 ? `set:${varied[0]}` : compares ? 'attackDifferenceMs' : 'attackMs';
  });
  protected readonly up = linkedSignal(() => (this.fresh().compares ? 'harmonicDistanceDb' : 'centroid'));

  protected readonly selected = linkedSignal<string[], number>({
    source: () => this.sweep.varied(),
    computation: () => 0,
  });
  protected readonly ticked = linkedSignal<string[], ReadonlySet<number>>({
    source: () => this.sweep.varied(),
    computation: () => new Set<number>(),
  });
  protected readonly chosen = computed(() => this.shown().find((t) => t.index === this.selected()));

  protected readonly points = computed<Point[]>(() => {
    const read = (t: Trial, axis: string) => (axis.startsWith('set:') ? t.set[axis.slice(4)] : t.measures[axis]);
    return this.shown().flatMap((t) => {
      const [x, y] = [read(t, this.across()), read(t, this.up())];
      if (x === undefined || y === undefined) return [];
      const kind = t.index === 0 ? 'draft' : this.sweep.best().has(t.index) ? 'best' : 'other';
      const label = `${this.title(t)}: ${this.label(this.up())} ${readable(y)}, ${this.label(this.across())} ${readable(x)}`;
      return [{ id: t.index, x, y, kind, label }];
    });
  });

  protected readonly copies = linkedSignal<
    string[],
    { letter: string; trial: Trial; audio: Float32Array<ArrayBuffer>[] }[]
  >({ source: () => this.sweep.varied(), computation: () => [] });
  protected readonly favourite = signal('');
  protected readonly reveal = signal(false);
  protected readonly known = computed(() => this.reveal() || this.favourite() !== '');

  protected parameter(key: string): Parameter | undefined {
    return this.design().parameters.find((p) => p.key === key);
  }

  protected name(key: string): string {
    return key.replaceAll('_', ' ');
  }

  protected label(axis: string): string {
    return this.axes().find((a) => a.key === axis)?.name ?? '';
  }

  protected title(trial: Trial): string {
    const set = Object.entries(trial.set).map(([key, value]) => `${this.name(key)} ${readable(value)}`);
    return `${trial.index ? `Variant ${trial.index}` : 'Draft'} (${set.join(', ')})`;
  }

  protected choose(index: number, key: string): void {
    const p = this.parameter(key);
    // The same parameter twice would vary once.
    if (p && this.ranges().some((r, i) => i !== index && r.key === key)) return this.edit(index, this.none);
    this.edit(index, p ? around(p) : this.none);
  }

  protected edit(index: number, change: Partial<Range>): void {
    const p = this.parameter(change.key ?? this.ranges()[index].key);
    const within = (v: number) => (p ? Math.min(p.max, Math.max(p.min, v || 0)) : v);
    this.ranges.update((all) =>
      all.map((r, i) => {
        if (i !== index) return r;
        const next = { ...r, ...change };
        const steps = Math.min(20, Math.max(2, Math.round(next.steps) || 2));
        return { ...next, from: within(next.from), to: within(next.to), steps };
      }),
    );
  }

  private async attempt(what: () => Promise<unknown>): Promise<void> {
    this.error.set('');
    this.busy.set(true);
    try {
      await what();
    } catch (error) {
      this.error.set((error as Error).message);
    } finally {
      this.busy.set(false);
    }
  }

  protected run(): Promise<void> {
    const request = { breath: this.breath(), take: this.studio.take()?.text };
    return this.attempt(() => this.sweep.run(this.design(), this.vary(), request));
  }

  protected play(trial: Trial): Promise<void> {
    return this.attempt(async () => this.studio.play(await this.sweep.audio(trial)));
  }

  protected keep(trial: Trial): void {
    this.instrument.send({ type: 'design.set', values: trial.set });
  }

  protected tick(index: number): void {
    this.ticked.update((ticked) => {
      const next = new Set(ticked);
      if (!next.delete(index)) next.add(index);
      return next;
    });
  }

  protected listen(): Promise<void> {
    const trials = this.shown().filter((t) => this.ticked().has(t.index));
    return this.attempt(async () => {
      this.favourite.set('');
      this.reveal.set(false);
      const copies = await this.sweep.blind(trials);
      this.copies.set(copies.map((c, i) => ({ ...c, letter: String.fromCharCode(65 + i) })));
    });
  }
}
