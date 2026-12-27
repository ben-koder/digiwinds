import { Component, computed, inject } from '@angular/core';
import { GlideChoice } from './glide-choice';
import { Instrument } from './instrument.service';
import { Setting } from './setting';

const told: Record<string, string> = {
  off: 'Every note starts on its pitch. Trills stay crisp.',
  autoCc5: 'Notes glide while the glide control of your instrument is raised above the value below.',
  cc65Gate: 'Notes glide while your instrument sends that its glide is switched on.',
  always: 'Every slurred note glides into the next.',
};

/** How notes are joined and bent while playing. How the controller is read is in the setup. */
@Component({
  selector: 'dw-glide',
  imports: [GlideChoice, Setting],
  template: `
    <div class="columns">
      <section class="panel">
        <h2>Glide</h2>
        <dw-glide-choice />
        <p class="hint">{{ told[mode()] }}</p>
        @if (mode() !== 'off') {
          <dw-setting label="Length of the glide" unit=" %" [min]="10" [max]="200" [value]="number('glideScale')" (changed)="set('glideScale', $event)" />
        }
        @if (mode() === 'autoCc5' || mode() === 'cc65Gate') {
          <dw-setting label="Starts above (CC 5)" [value]="number('glideThreshold')" (changed)="set('glideThreshold', $event)" />
        }
      </section>
      <section class="panel">
        <div class="head">
          <h2>Pitch bend</h2>
          <label class="push">
            <span class="hidden">Pitch bend on</span>
            <input type="checkbox" [checked]="settings()?.['bendEnabled']" (change)="set('bendEnabled', $any($event.target).checked)" />
          </label>
        </div>
        <dw-setting
          label="Range"
          [unit]="number('bendRangeOverride') ? ' semitones' : ': the range of each sound'"
          [max]="12"
          [value]="number('bendRangeOverride')"
          (changed)="set('bendRangeOverride', $event)"
        />
        <p class="hint">With 0, a full bend goes as far as each sound says it should.</p>
      </section>
      @if (instrument.sound()?.engine === 'ewi') {
        <section class="panel">
          <div class="head">
            <h2>Octave below</h2>
            <label class="push">
              <span class="hidden">Octave below on</span>
              <input
                type="checkbox"
                [checked]="instrument.settings()?.octave"
                (change)="instrument.send({ type: 'octave', on: $any($event.target).checked })"
              />
            </label>
          </div>
          <p class="hint">Every note sounds with the one an octave lower. Only the EWI 4000s sounds have this.</p>
        </section>
      }
    </div>
  `,
})
export class GlidePanel {
  protected readonly instrument = inject(Instrument);
  protected readonly told = told;
  protected readonly settings = computed(() => this.instrument.controller()?.settings);
  protected readonly mode = computed(() => String(this.settings()?.['glideMode'] ?? 'off'));

  protected number(key: string): number {
    return Number(this.settings()?.[key] ?? 0);
  }

  protected set(key: string, value: number | boolean): void {
    this.instrument.send({ type: 'controller.set', values: { [key]: value } });
  }
}
