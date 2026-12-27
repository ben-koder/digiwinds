import { Component, computed, inject } from '@angular/core';
import { Icon } from './icon';
import { Instrument, engines } from './instrument.service';
import { Nav } from './nav.service';
import { Setting } from './setting';

/** The piece or take that is playing, on whatever page: its place, and what can be done meanwhile. */
@Component({
  selector: 'dw-player',
  imports: [Icon, Setting],
  template: `
    @if (piece(); as demo) {
      @let now = instrument.performance()!;
      <section class="panel" aria-label="Playing now">
        <div class="head">
          <button class="primary" (click)="stop()"><dw-icon name="stop" />Stop</button>
          <div class="what">
            <h2>{{ demo.title }}</h2>
            <p class="hint">
              @if (now.yours) {
                You have the tune. The lead comes back when you pause.
              } @else {
                {{ demo.composer }} · Change the sound while it plays, or play along to take the tune.
              }
            </p>
          </div>
          @if (instrument.settings(); as settings) {
            <dw-setting
              label="Band"
              [max]="100"
              [value]="settings.band"
              (changed)="instrument.send({ type: 'demo.band', value: $event })"
            />
          }
        </div>
        <progress [max]="now.seconds" [value]="now.at" aria-label="Position in the piece"></progress>
        @if (nav.page().id === 'listen') {
        <div class="row" role="group" aria-label="Sounds that suit the lead">
          @for (entry of suggested(); track entry.id) {
            <button
              class="chip"
              [attr.aria-pressed]="entry.id === instrument.sound()?.instrument"
              (click)="instrument.send({ type: 'instrument', id: entry.id })"
            >
              {{ entry.title }} · {{ engines[entry.engine] }}
            </button>
          }
        </div>
        }
      </section>
    } @else if (instrument.settings()?.playing; as take) {
      <section class="panel" aria-label="Playing now">
        <div class="head">
          <button class="primary" (click)="stop()"><dw-icon name="stop" />Stop</button>
          <h2>{{ take }}</h2>
        </div>
      </section>
    }
  `,
  styles: `
    :host {
      display: contents;
    }

    .panel {
      border-color: var(--accent-fill);
    }

    .panel {
      flex: none;
      gap: 0.6rem;
      padding-block: 0.7rem;
    }

    .what {
      flex: 1 1 12rem;
    }

    dw-setting {
      width: 9rem;
    }

    .row {
      gap: 0.4rem;
    }
  `,
})
export class Player {
  protected readonly instrument = inject(Instrument);
  protected readonly nav = inject(Nav);
  protected readonly engines = engines;

  protected readonly piece = computed(() =>
    this.instrument.demos().find((demo) => demo.id === this.instrument.performance()?.id),
  );
  protected readonly suggested = computed(() => {
    const library = this.instrument.library();
    return (this.piece()?.suggested ?? []).flatMap((id) => library.find((e) => e.id === id) ?? []);
  });

  protected stop(): void {
    this.instrument.send({ type: 'take.stop' });
  }
}
