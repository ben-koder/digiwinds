import { Component, computed, inject } from '@angular/core';
import { EffectChoice } from '../effect-choice';
import { GlideChoice } from '../glide-choice';
import { Instrument, engines } from '../instrument.service';
import { Nav } from '../nav.service';
import { PresetGrid } from '../preset-grid';
import { Setting } from '../setting';

/** On stage: what sounds, large; the presets to change it at one press; the few settings used live. */
@Component({
  selector: 'dw-play-page',
  imports: [EffectChoice, GlideChoice, PresetGrid, Setting],
  template: `
    @if (instrument.sound(); as sound) {
      <section class="sound" aria-label="The sound">
        <p class="hint">{{ engines[sound.engine] }}</p>
        <h2>{{ sound.title }}</h2>
        <div class="row">
          <a class="button" aria-label="Change the sound" [href]="nav.link('sounds')">Change</a>
          @if (guest()) {
            <a class="button" [href]="nav.link('listen')">Listen to a piece</a>
          }
        </div>
        @if (sound.pending) {
          <div class="notice">
            <span>The new sound waits for a rest.</span>
            <button (click)="instrument.send({ type: 'switchNow' })">Switch now</button>
            <button (click)="instrument.send({ type: 'cancelSwitch' })">Keep the old one</button>
          </div>
        }
      </section>
    }
    <dw-preset-grid />
    @if (instrument.settings(); as settings) {
      <section class="panel settings" aria-label="Settings now">
        <dw-effect-choice />
        <dw-glide-choice />
        <label class="check">
          <input
            type="checkbox"
            [checked]="instrument.controller()?.settings?.['bendEnabled']"
            (change)="bend($any($event.target).checked)"
          />
          Pitch bend
        </label>
        <dw-setting
          label="Volume"
          [max]="100"
          [value]="settings.volume"
          (changed)="instrument.send({ type: 'volume', value: $event })"
        />
      </section>
    }
  `,
  styles: `
    :host {
      display: grid;
      grid-template:
        'sound presets' auto
        'settings presets' 1fr
        / clamp(15rem, 30cqi, 21rem) minmax(0, 1fr);
      gap: 1rem 1.25rem;
    }

    .sound {
      grid-area: sound;
      display: grid;
      gap: 0.35rem;

      & h2 {
        font-size: clamp(1.75rem, 1.1rem + 2.2cqi, 2.75rem);
        font-weight: 620;
        font-stretch: 112%;
        line-height: 1.05;
        text-wrap: balance;
      }

      & .row {
        margin-top: 0.35rem;
      }
    }

    dw-preset-grid {
      grid-area: presets;
    }

    .settings {
      grid-area: settings;
      align-self: start;
    }

    @container main (width < 40rem) {
      :host {
        grid-template:
          'sound'
          'presets'
          'settings'
          / minmax(0, 1fr);
      }
    }
  `,
})
export class PlayPage {
  protected readonly instrument = inject(Instrument);
  protected readonly nav = inject(Nav);
  protected readonly engines = engines;
  /** Whoever opens the page to look around finds something to hear. */
  protected readonly guest = computed(() => this.instrument.link() === 'page' && !this.instrument.performance());

  protected bend(on: boolean): void {
    this.instrument.send({ type: 'controller.set', values: { bendEnabled: on } });
  }
}
