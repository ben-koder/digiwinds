import { Component, computed, inject } from '@angular/core';
import { Instrument } from './instrument.service';
import { Tuning } from './protocol';
import { Setting } from './setting';

const names = ['C', 'C♯', 'D', 'E♭', 'E', 'F', 'F♯', 'G', 'G♯', 'A', 'B♭', 'B'];
const pitches = [
  { a4: 392, name: 'French, about 1700' },
  { a4: 415, name: 'Baroque' },
  { a4: 430, name: 'Classical' },
  { a4: 440, name: 'Modern' },
  { a4: 442, name: 'Many orchestras' },
  { a4: 466, name: 'Venetian, high' },
];

/** The reference pitch and how the octave is divided, for old music and for playing with others. */
@Component({
  selector: 'dw-tuning',
  imports: [Setting],
  template: `
    @if (instrument.settings()?.tuning; as tuning) {
      <section class="panel">
        <div class="row fields">
          <label class="field">
            Pitch
            <select (change)="set({ a4: +$any($event.target).value })">
              @for (p of pitches; track p.a4) {
                <option [value]="p.a4" [selected]="p.a4 === tuning.a4">{{ p.a4 }} Hz · {{ p.name }}</option>
              }
              @if (!known()) {
                <option [value]="tuning.a4" selected>{{ tuning.a4 }} Hz</option>
              }
            </select>
          </label>
          <label class="field">
            Temperament
            <select (change)="set({ temperament: $any($event.target).value })">
              @for (t of instrument.temperaments(); track t.id) {
                <option [value]="t.id" [selected]="t.id === tuning.temperament">{{ t.name }}</option>
              }
            </select>
          </label>
          @if (tuning.temperament !== 'equal') {
            <label class="field">
              From (sounding note)
              <select (change)="set({ root: +$any($event.target).value })">
                @for (name of names; track name) {
                  <option [value]="$index" [selected]="$index === tuning.root">{{ name }}</option>
                }
              </select>
            </label>
          }
        </div>
        <dw-setting label="A4" unit=" Hz" [min]="380" [max]="480" [value]="tuning.a4" (changed)="set({ a4: $event })" />
      </section>
    }
  `,
})
export class TuningPanel {
  protected readonly instrument = inject(Instrument);
  protected readonly names = names;
  protected readonly pitches = pitches;

  private readonly tuning = computed(() => this.instrument.settings()?.tuning);
  protected readonly known = computed(() => pitches.some((p) => p.a4 === this.tuning()?.a4));

  protected set(values: Partial<Tuning>): void {
    this.instrument.send({ type: 'tuning.set', values });
  }
}
