import { Component, computed, inject, input, signal } from '@angular/core';
import { Design } from './protocol';
import { Card, Studio, undone } from './studio.service';

/** Everything that can be measured about how the draft plays, beside the original. */
@Component({
  selector: 'dw-score-card',
  host: { class: 'panel' },
  template: `
    <h2>The whole sound</h2>
    <div class="row">
      <button [disabled]="busy()" (click)="run()">
        {{ busy() ? 'Playing every third note…' : 'Judge the whole sound' }}
      </button>
      <p class="hint grow">
        Plays the range softly and loudly, swelling, slurred and repeated.
        {{
          studio.reference()
            ? 'The recording is one of its references.'
            : 'With a recording above, its tone and attacks count too.'
        }}
      </p>
    </div>
    @if (error()) {
      <p class="error" role="alert">{{ error() }}</p>
    }
    @if (cards(); as cards) {
      @if (stale()) {
        <p class="hint">The draft has changed since this was measured.</p>
      }
      <div class="scroll">
        <table>
          <caption>
            In all: draft {{ cards.draft.sounds[0].cost.toFixed(1) }}, original
            {{ cards.original.sounds[0].cost.toFixed(1) }}. Lower is better; it is no judgement by ear.
          </caption>
          <thead>
            <tr><th>Measure</th><th>Draft</th><th>Original</th><th>A fault from</th></tr>
          </thead>
          <tbody>
            @for (row of rows(); track row.what) {
              <tr>
                <th>{{ row.what }}</th>
                @for (value of [row.draft, row.original]; track $index) {
                  <td [class.fault]="value !== undefined && value > row.limit">
                    {{ value === undefined ? '–' : value.toFixed(1) }}
                    @if (value !== undefined && value > row.limit) {
                      <span aria-label="fault">!</span>
                    }
                  </td>
                }
                <td>{{ row.limit }} {{ row.unit }}</td>
              </tr>
            }
          </tbody>
        </table>
      </div>
    }
  `,
  styles: `
    .fault {
      color: var(--alert);
      font-weight: 600;
    }

    td:last-child {
      color: var(--quiet);
    }
  `,
})
export class ScoreCard {
  readonly design = input.required<Design>();
  protected readonly studio = inject(Studio);
  protected readonly busy = signal(false);
  protected readonly error = signal('');
  protected readonly cards = signal<{ draft: Card; original: Card; of: string } | undefined>(undefined);
  protected readonly stale = computed(() => this.cards()?.of !== JSON.stringify(this.design().document));

  /** The draft's worst first. */
  protected readonly rows = computed(() => {
    const cards = this.cards();
    if (!cards) return [];
    const value = (card: Card, what: string) =>
      card.lines.find((l) => l.what === what)?.values[0] ?? undefined;
    return cards.draft.lines
      .map(({ what, unit, limit }) => ({
        what,
        unit,
        limit,
        draft: value(cards.draft, what),
        original: value(cards.original, what),
      }))
      .sort((a, b) => (b.draft ?? 0) / b.limit - (a.draft ?? 0) / a.limit);
  });

  protected async run(): Promise<void> {
    const design = this.design();
    this.busy.set(true);
    this.error.set('');
    try {
      const [draft, original] = await this.studio.cards([
        { document: design.document },
        { document: design.document, values: undone(design) },
      ]);
      this.cards.set({ draft, original, of: JSON.stringify(design.document) });
    } catch (error) {
      this.error.set((error as Error).message);
    } finally {
      this.busy.set(false);
    }
  }
}
