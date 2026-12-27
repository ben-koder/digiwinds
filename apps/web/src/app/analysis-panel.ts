import { Component, computed, inject, signal } from '@angular/core';
import { Instrument } from './instrument.service';
import { LineChart, Series } from './line-chart';
import { ScoreCard } from './score-card';
import { Setting } from './setting';
import { SpectrogramView } from './spectrogram';
import { Rendered, Studio, undone } from './studio.service';
import { SweepPanel } from './sweep-panel';

const measureNames: Record<string, string> = {
  harmonicDistanceDb: 'Harmonic distance, dB',
  pitchErrorCents: 'Pitch error, cents',
  attackDifferenceMs: 'Attack difference, ms',
  levelSpanDifferenceDb: 'Level span difference, dB',
};

/** Before and after, by ear and by measure, beside a recording if there is one. */
@Component({
  selector: 'dw-analysis',
  imports: [LineChart, ScoreCard, Setting, SpectrogramView, SweepPanel],
  template: `
    <section class="panel">
      <h2>One phrase, before and after</h2>
      <div class="choices">
        <label class="field">
          Recording to compare with
          <input type="file" accept="audio/*" (change)="choose($event)" />
        </label>
        <label class="field">
          Phrase played (a take, .jsonl)
          <input type="file" accept=".jsonl" (change)="phrase($event)" />
        </label>
        <dw-setting label="Breath" [min]="1" [value]="breath()" (changed)="breath.set($event)" />
      </div>
      <div class="row">
        <button class="primary" [disabled]="busy()" (click)="run()">{{ busy() ? 'Rendering …' : 'Render and measure' }}</button>
        @if (studio.reference()) {
          <button (click)="forget()">Remove the recording</button>
        }
        <p class="hint grow">
          {{
            studio.take()
              ? 'Plays ' + studio.take()!.name + '.'
              : studio.reference()
                ? 'Plays the notes of the recording at this breath. Slurred notes count as one: give the take.'
                : 'Without a take or a recording, a test phrase is played.'
          }}
        </p>
      </div>
    @if (error()) {
      <p class="error" role="alert">{{ error() }}</p>
    }
    @if (sides().length) {
      @if (stale()) {
        <p class="hint">The draft has changed since this was measured.</p>
      }
      <div class="row">
        @for (side of sides(); track side.name) {
          <button (click)="studio.play(side.audio)">
            <i [style.background]="side.color"></i>Play the {{ side.name }}
          </button>
        }
        <button (click)="studio.stop()">Stop</button>
      </div>
      @for (problem of problems(); track problem) {
        <p class="error">{{ problem }}</p>
      }
      @if (measures().length) {
        <table>
          <caption>Against the recording: lower is closer</caption>
          <thead>
            <tr><th>Measure</th><th>Draft</th><th>Original</th></tr>
          </thead>
          <tbody>
            @for (row of measures(); track row.name) {
              <tr><th>{{ row.name }}</th><td>{{ row.draft }}</td><td>{{ row.original }}</td></tr>
            }
          </tbody>
        </table>
      }
      <dw-line-chart title="Level over time" [series]="envelopes()" [label]="seconds" />
      @if (noteCount() > 1) {
        <label class="field note">
          Note
          <select (change)="note.set(+$any($event.target).value)">
            @for (n of noteList(); track $index) {
              <option [value]="$index" [selected]="$index === note()">{{ $index + 1 }}: MIDI {{ n.midi }}</option>
            }
          </select>
        </label>
      }
      <dw-line-chart title="Harmonics of the note" [series]="harmonics()" [label]="harmonic" [dots]="true" />
      @for (side of sides(); track side.name) {
        <dw-spectrogram [title]="side.name" [data]="side.analysis.spectrogram" />
      }
      <details>
        <summary>Notes as numbers</summary>
        <div class="scroll">
        <table>
          <thead>
            <tr><th></th><th>MIDI</th><th>cents</th><th>level dB</th><th>attack ms</th><th>noise dB</th><th>harmonics dB</th></tr>
          </thead>
          <tbody>
            @for (side of sides(); track side.name) {
              @for (n of side.analysis.notes; track $index) {
                <tr>
                  <th>{{ side.name }} {{ $index + 1 }}</th>
                  <td>{{ n.midi }}</td>
                  <td>{{ n.cents }}</td>
                  <td>{{ n.levelDb }}</td>
                  <td>{{ n.attackMs }}</td>
                  <td>{{ n.noiseToToneDb }}</td>
                  <td>{{ n.harmonicsDb.slice(0, 12).join(' ') }}</td>
                </tr>
              }
            }
          </tbody>
        </table>
        </div>
      </details>
    }
    </section>
    @if (instrument.design(); as design) {
      <dw-score-card [design]="design" />
      <dw-sweep [design]="design" [breath]="breath()" />
    }
  `,
  styles: `
    :host:not([hidden]) {
      display: grid;
      grid-template-columns: minmax(0, 1fr);
      gap: 1rem;
    }

    .choices {
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(min(100%, 14rem), 1fr));
      gap: 0.8rem 1.2rem;
    }

    .note {
      justify-self: start;
    }

    button i {
      width: 0.8rem;
      height: 0.2rem;
    }
  `,
})
export class AnalysisPanel {
  protected readonly instrument = inject(Instrument);
  protected readonly studio = inject(Studio);

  protected readonly breath = signal(90);
  protected readonly busy = signal(false);
  protected readonly error = signal('');
  protected readonly note = signal(0);
  private readonly rendered = signal<{ draft: Rendered; original: Rendered; of: string } | undefined>(
    undefined,
  );

  protected readonly stale = computed(
    () => this.rendered()?.of !== JSON.stringify(this.instrument.design()?.document),
  );

  protected readonly sides = computed(() => {
    const rendered = this.rendered();
    if (!rendered) return [];
    const sides = [
      { name: 'draft', color: 'var(--series-1)', ...rendered.draft },
      { name: 'original', color: 'var(--series-2)', ...rendered.original },
    ];
    const reference = this.studio.reference();
    if (reference) sides.push({ ...reference, name: 'recording', color: 'var(--series-3)' });
    return sides;
  });

  protected readonly problems = computed(() => this.rendered()?.draft.analysis.problems ?? []);

  protected readonly measures = computed(() => {
    const draft = this.rendered()?.draft.analysis.measures;
    const original = this.rendered()?.original.analysis.measures;
    return Object.entries(measureNames)
      .filter(([key]) => draft?.[key] !== undefined || original?.[key] !== undefined)
      .map(([key, name]) => ({
        name,
        draft: draft?.[key]?.toFixed(2) ?? '–',
        original: original?.[key]?.toFixed(2) ?? '–',
      }));
  });

  protected readonly envelopes = computed<Series[]>(() =>
    this.sides().map((s) => ({ name: s.name, color: s.color, values: s.analysis.envelopeDb })),
  );

  protected readonly noteList = computed(() => this.rendered()?.draft.analysis.notes ?? []);
  protected readonly noteCount = computed(() => this.noteList().length);

  protected readonly harmonics = computed<Series[]>(() =>
    this.sides().map((s) => ({
      name: s.name,
      color: s.color,
      values: s.analysis.notes[this.note()]?.harmonicsDb ?? [],
    })),
  );

  protected readonly seconds = (i: number) => `${(i / 100).toFixed(2)} s`;
  protected readonly harmonic = (i: number) => `${i + 1}`;

  protected async run(): Promise<void> {
    const design = this.instrument.design();
    if (!design) return;
    this.busy.set(true);
    this.error.set('');
    try {
      const request = { document: design.document, breath: this.breath(), take: this.studio.take()?.text };
      const draft = await this.studio.measure(request);
      const original = await this.studio.measure({ ...request, values: undone(design) });
      this.rendered.set({ draft, original, of: JSON.stringify(design.document) });
      this.note.set(Math.min(this.note(), Math.max(0, draft.analysis.notes.length - 1)));
    } catch (error) {
      this.error.set((error as Error).message);
    } finally {
      this.busy.set(false);
    }
  }

  protected async choose(event: Event): Promise<void> {
    const file = (event.target as HTMLInputElement).files?.[0];
    if (!file) return;
    this.error.set('');
    this.rendered.set(undefined);
    try {
      await this.studio.load(await file.arrayBuffer(), file.name);
      await this.run();
    } catch (error) {
      this.error.set(`${file.name}: ${(error as Error).message}`);
    }
  }

  protected async phrase(event: Event): Promise<void> {
    const file = (event.target as HTMLInputElement).files?.[0];
    this.studio.take.set(file && { name: file.name, text: await file.text() });
  }

  protected forget(): void {
    this.rendered.set(undefined);
    void this.studio.forget();
  }
}
