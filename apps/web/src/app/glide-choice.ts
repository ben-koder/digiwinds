import { Component, computed, inject } from '@angular/core';
import { Instrument } from './instrument.service';

/** Whether notes glide into each other. */
@Component({
  selector: 'dw-glide-choice',
  template: `
    <label class="field">
      Glide
      <select (change)="choose($any($event.target).value)">
        @for (mode of instrument.controllerChoices()['glideMode']; track mode.id) {
          <option [value]="mode.id" [selected]="mode.id === chosen()">{{ mode.name }}</option>
        }
      </select>
    </label>
  `,
})
export class GlideChoice {
  protected readonly instrument = inject(Instrument);
  protected readonly chosen = computed(() => this.instrument.controller()?.settings['glideMode']);

  protected choose(mode: string): void {
    this.instrument.send({ type: 'controller.set', values: { glideMode: mode } });
  }
}
