import { Component, computed, inject } from '@angular/core';
import { Instrument } from './instrument.service';

const CUSTOM = 'Custom';

/** The effects as one choice. */
@Component({
  selector: 'dw-effect-choice',
  template: `
    <label class="field">
      Effects
      <select (change)="choose($any($event.target).value)">
        @for (p of instrument.effectPresets(); track p.name) {
          <option [value]="p.name" [selected]="p.name === chosen()">{{ p.name }}</option>
        }
        @if (chosen() === custom) {
          <option [value]="custom" selected>{{ custom }}</option>
        }
      </select>
    </label>
  `,
})
export class EffectChoice {
  protected readonly instrument = inject(Instrument);
  protected readonly custom = CUSTOM;

  protected readonly chosen = computed(() => this.instrument.preset()?.now.effects ?? CUSTOM);

  protected choose(name: string): void {
    const values = this.instrument.effectPresets().find((p) => p.name === name)?.values;
    if (values) this.instrument.send({ type: 'effects.set', values });
  }
}
