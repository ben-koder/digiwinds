import { Component, inject } from '@angular/core';
import { EffectChoice } from './effect-choice';
import { Instrument } from './instrument.service';
import { Setting } from './setting';

const groups = [
  {
    name: 'Room',
    settings: [
      { key: 'roomMix', name: 'Amount' },
      { key: 'reverbLevel', name: 'Level' },
      { key: 'reverbTime', name: 'Length' },
      { key: 'reverbDamp', name: 'Damping' },
      { key: 'reverbDensity', name: 'Density' },
    ],
  },
  {
    name: 'Echo',
    settings: [
      { key: 'delayLevel', name: 'Level' },
      { key: 'delayTime', name: 'Time' },
      { key: 'delayFeedback', name: 'Repeats' },
      { key: 'delayDamp', name: 'Damping' },
      { key: 'delayPingPong', name: 'Side to side' },
    ],
  },
  {
    name: 'Chorus',
    on: 'chorusOn',
    settings: [
      { key: 'chorusRate', name: 'Speed' },
      { key: 'chorusDepth', name: 'Depth' },
      { key: 'chorusWet', name: 'Amount' },
      { key: 'chorusFeedback', name: 'Feedback' },
    ],
  },
  {
    name: 'Colour',
    settings: [
      { key: 'drive', name: 'Drive' },
      { key: 'tone', name: 'Dark to bright', min: -64, max: 63 },
    ],
  },
];

/** The effects after the sound: its own, none, or a rack shared by all sounds. */
@Component({
  selector: 'dw-effects',
  imports: [EffectChoice, Setting],
  template: `
    @if (instrument.effects(); as effects) {
      <div class="row fields">
        <dw-effect-choice />
        <p class="hint">
          @switch (effects['mode']) {
            @case ('custom') {
              These effects stay when you change the sound.
            }
            @case ('dry') {
              No effects. Move anything below to add some.
            }
            @default {
              Every sound brings its own effects. Move anything below to use the same ones for all.
            }
          }
        </p>
      </div>
      <div class="columns">
        @for (group of groups; track group.name) {
          <section class="panel" [class.off]="effects['mode'] !== 'custom'">
            <div class="head">
              <h2>{{ group.name }}</h2>
              @if (group.on; as key) {
                <label class="push">
                  <span class="hidden">{{ group.name }} on</span>
                  <input type="checkbox" [checked]="effects[key]" (change)="set(key, $any($event.target).checked)" />
                </label>
              }
            </div>
            @for (setting of group.settings; track setting.key) {
              <dw-setting
                [label]="setting.name"
                [value]="+effects[setting.key]"
                [min]="setting.min ?? 0"
                [max]="setting.max ?? 127"
                (changed)="set(setting.key, $event)"
              />
            }
          </section>
        }
      </div>
    }
  `,
  styles: `
    :host {
      display: grid;
      grid-template-columns: minmax(0, 1fr);
      gap: 1rem;
    }

    dw-effect-choice {
      width: 16rem;
    }

    .columns {
      grid-template-columns: repeat(auto-fit, minmax(min(100%, 14rem), 1fr));
    }

    .off dw-setting {
      opacity: 0.55;
    }
  `,
})
export class EffectsPanel {
  protected readonly instrument = inject(Instrument);
  protected readonly groups: {
    name: string;
    on?: string;
    settings: { key: string; name: string; min?: number; max?: number }[];
  }[] = groups;

  /** Changing one effect brings in the shared rack. */
  protected set(key: string, value: number | boolean): void {
    this.instrument.send({ type: 'effects.set', values: { mode: 'custom', [key]: value } });
  }
}
