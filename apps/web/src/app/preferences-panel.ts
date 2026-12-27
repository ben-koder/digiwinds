import { Component, inject } from '@angular/core';
import { Instrument } from './instrument.service';
import { Look, looks } from './look.service';
import { Wake } from './wake.service';

/** How the app behaves, as opposed to how it sounds. */
@Component({
  selector: 'dw-preferences',
  template: `
    <div class="columns">
      @if (instrument.settings(); as settings) {
        <section class="panel">
          <h2>Changing the sound</h2>
          <label class="check">
            <input
              type="checkbox"
              [checked]="settings.switchAtRest"
              (change)="instrument.send({ type: 'switchAtRest', on: $any($event.target).checked })"
            />
            Wait for a rest
          </label>
          <p class="hint">A sound or preset chosen while a note sounds comes in at the next breath.</p>
          <label class="check">
            <input
              type="checkbox"
              [checked]="settings.autoAudition"
              (change)="instrument.send({ type: 'autoAudition', on: $any($event.target).checked })"
            />
            Hear each sound when it is chosen
          </label>
        </section>
      }
      <section class="panel">
        <h2>Appearance</h2>
        <div class="segments" role="group" aria-label="Appearance">
          @for (option of looks; track option.id) {
            <button [attr.aria-pressed]="look.chosen() === option.id" (click)="look.chosen.set(option.id)">{{ option.name }}</button>
          }
        </div>
      </section>
      <section class="panel">
        <h2>Screen</h2>
        @if (wake.possible) {
          <label class="check">
            <input type="checkbox" [checked]="wake.on()" (change)="wake.on.set($any($event.target).checked)" />
            Keep the screen on
          </label>
          <p class="hint">The device does not go to sleep while DigiWinds is shown.</p>
        } @else {
          <p class="hint">
            This browser cannot keep the screen on for this page. It takes HTTPS or <code>localhost</code>.
          </p>
        }
      </section>
      <section class="panel">
        <h2>On the computer's keyboard</h2>
        <dl>
          <div><dt><span class="keycap">1</span> to <span class="keycap">9</span>, <span class="keycap">0</span></dt><dd>Presets</dd></div>
          <div><dt><span class="keycap">A</span> to <span class="keycap">K</span></dt><dd>Notes from C to C</dd></div>
          <div><dt><span class="keycap">Alt</span> <span class="keycap">1</span></dt><dd>Presets inside the console</dd></div>
        </dl>
      </section>
      <section class="panel">
        <h2>About DigiWinds</h2>
        <p class="hint">
          Free software under the GNU GPL, version 3 or later:
          <a href="https://github.com/ben-koder/digiwinds" target="_blank" rel="noopener">source code</a> and
          <a href="https://github.com/ben-koder/digiwinds/blob/main/CREDITS.md" target="_blank" rel="noopener">credits</a>.
          The typeface Archivo is under the <a href="licenses/archivo-LICENSE.txt" target="_blank">SIL Open Font License</a>.
        </p>
      </section>
    </div>
  `,
  styles: `
    .segments {
      justify-self: start;
    }

    dl {
      display: grid;
      gap: 0.5rem;
      font-size: 0.875rem;

      & div {
        display: flex;
        align-items: center;
        gap: 0.8rem;
      }
    }

    dt {
      width: 7.5rem;
      color: var(--quiet);
    }
  `,
})
export class PreferencesPanel {
  protected readonly instrument = inject(Instrument);
  protected readonly look = inject(Look);
  protected readonly wake = inject(Wake);
  protected readonly looks = looks;
}
