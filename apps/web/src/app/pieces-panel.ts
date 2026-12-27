import { Component, inject } from '@angular/core';
import { Icon } from './icon';
import { Instrument } from './instrument.service';
import { Demo } from './protocol';

/** Pieces played by simulated players: the lead has the chosen instrument, also when that changes. */
@Component({
  selector: 'dw-pieces',
  imports: [Icon],
  template: `
    <p class="hint">
      Simulated players and the sounds of DigiWinds: nothing here is a recording. Change the sound while a piece
      plays, or play along and take the tune.
    </p>
    <ul class="columns">
      @for (demo of instrument.demos(); track demo.id) {
        <li class="panel">
          <div class="head">
            <div class="what">
              <h2>{{ demo.title }}</h2>
              <p class="hint">{{ demo.kind }} · {{ demo.composer }}</p>
            </div>
            @if (demo.id === instrument.performance()?.id) {
              <button (click)="send('take.stop')"><dw-icon name="stop" />Stop<span class="hidden"> {{ demo.title }}</span></button>
            } @else {
              <button (click)="play(demo)"><dw-icon name="start" />Play<span class="hidden"> {{ demo.title }}</span></button>
            }
          </div>
          <details>
            <summary>About this piece</summary>
            <p>{{ demo.about }}</p>
            <p>With {{ demo.band.join(', ') }}.</p>
            <p>{{ demo.rights }}</p>
          </details>
        </li>
      }
    </ul>
  `,
  styles: `
    :host {
      display: grid;
      gap: 1rem;
    }

    .head {
      flex-wrap: nowrap;
      align-items: start;
    }

    .what {
      flex: 1;
    }

    details {
      font-size: var(--small);
      color: var(--quiet);

      & p {
        margin-top: 0.4rem;
      }
    }
  `,
})
export class PiecesPanel {
  protected readonly instrument = inject(Instrument);

  protected send(type: string, more: Record<string, unknown> = {}): void {
    this.instrument.resume();
    this.instrument.send({ type, ...more });
  }

  /** It begins with a sound that suits it, unless one is chosen already or being designed. */
  protected play(demo: Demo): void {
    const chosen = this.instrument.sound()?.instrument ?? '';
    if (!this.instrument.design() && !demo.suggested.includes(chosen)) {
      this.send('instrument', { id: demo.suggested[0] });
    }
    this.send('demo.play', { id: demo.id });
  }
}
