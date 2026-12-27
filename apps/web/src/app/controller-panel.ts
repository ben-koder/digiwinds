import { Component, computed, inject } from '@angular/core';
import { Instrument } from './instrument.service';
import { LineChart, Series } from './line-chart';
import { Setting } from './setting';

const selects = [
  { key: 'profile', name: 'Controller' },
  { key: 'breathSource', name: 'Breath comes from' },
  { key: 'bendSource', name: 'Bend comes from' },
];

/** How the player's controller is read: what it sends, and the player's own range and response. */
@Component({
  selector: 'dw-controller',
  imports: [LineChart, Setting],
  template: `
    @if (instrument.controller(); as controller) {
      <section class="panel">
        <div class="choices">
          @for (choice of selects; track choice.key) {
            <label class="field">
              {{ choice.name }}
              <select (change)="set(choice.key, $any($event.target).value)">
                @for (option of instrument.controllerChoices()[choice.key]; track option.id) {
                  <option [value]="option.id" [selected]="option.id === controller.settings[choice.key]">
                    {{ option.name }}
                  </option>
                }
              </select>
            </label>
          }
        </div>
        <p class="hint">{{ controller.note }}</p>
      </section>
      <section class="panel calibration" [class.running]="controller.calibration">
        <h2>Calibration</h2>
          <p aria-live="polite">
            @switch (controller.calibration) {
              @case ('rest') {
                <b>1 of 2.</b> Hold the instrument as when playing, and do not blow for a few seconds.
              }
              @case ('play') {
                <b>2 of 2.</b> Blow as hard as you ever do, and bend fully both ways.
              }
              @default {
                Finds the range you use: idle breath, hardest breath and bend.
              }
            }
          </p>
          <button [class.primary]="controller.calibration" (click)="send('controller.calibrate')">
            {{ controller.calibration === 'rest' ? 'Next' : controller.calibration ? 'Finish' : 'Calibrate' }}
          </button>
          @if (controller.calibration) {
            <button (click)="send('controller.cancel')">Cancel</button>
          }
      </section>

        <div class="columns">
          <section class="panel">
            <dw-line-chart
              title="Breath: sent, and what the sound gets"
              unit="%"
              [series]="breath()"
              [floor]="0"
              [ceiling]="100"
              [marker]="breathNow()"
            />
            <dw-setting label="Floor" [max]="100" [value]="number('breathFloor')" (changed)="set('breathFloor', $event)" />
            <dw-setting label="Maximum" [value]="number('breathMax')" (changed)="set('breathMax', $event)" />
            <dw-setting label="Curve" [min]="-100" [max]="100" [value]="number('breathCurve')" (changed)="set('breathCurve', $event)" />
            <dw-setting label="Sensitivity" unit=" %" [min]="50" [max]="200" [value]="number('breathGain')" (changed)="set('breathGain', $event)" />
          </section>
          <section class="panel">
            <dw-line-chart
              title="Bend: sent, and what the sound gets"
              unit="%"
              [series]="bend()"
              [floor]="-100"
              [ceiling]="100"
              [label]="percent"
              [marker]="bendNow()"
            />
            <dw-setting label="Dead zone" unit=" %" [max]="30" [value]="number('bendDeadzone')" (changed)="set('bendDeadzone', $event)" />
            <dw-setting label="Full bend at" unit=" %" [min]="40" [max]="100" [value]="number('bendFull')" (changed)="set('bendFull', $event)" />
            <dw-setting label="Curve" [min]="-100" [max]="100" [value]="number('bendCurve')" (changed)="set('bendCurve', $event)" />
          </section>
        </div>
        <section class="panel">
          <div class="head">
            <h2>What arrives</h2>
            <button class="chip push" [disabled]="!instrument.monitor().length" (click)="send('monitor.clear')">Clear</button>
          </div>
        <div class="scroll">
          <table class="wide">
            <thead>
              <tr>
                <th>Input</th>
                <th class="number">Last</th>
                <th class="number">Range</th>
                <th>Goes to</th>
                <th class="number">As</th>
              </tr>
            </thead>
            <tbody>
              @for (row of instrument.monitor(); track row.input + row.channel) {
                <tr [class.ignored]="!row.used">
                  <td>{{ row.input }}{{ row.channel > 1 ? ' · channel ' + row.channel : '' }}</td>
                  <td class="number">{{ row.raw }}</td>
                  <td class="number">{{ row.low }} to {{ row.high }}</td>
                  <td>{{ row.used ? row.route : 'Ignored: ' + row.route }}</td>
                  <td class="number">{{ row.mapped }}</td>
                </tr>
              } @empty {
                <tr>
                  <td colspan="5" class="hint">Nothing yet. Play something.</td>
                </tr>
              }
            </tbody>
          </table>
        </div>
        </section>
    }
  `,
  styles: `
    :host {
      display: grid;
      grid-template-columns: minmax(0, 1fr);
      gap: 1rem;
    }

    .choices {
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(min(100%, 13rem), 1fr));
      gap: 0.8rem;
    }

    .calibration {
      grid-template-columns: minmax(0, 1fr) auto auto;
      align-items: center;
      gap: 0.4rem 0.6rem;

      & h2 {
        grid-column: 1 / -1;
      }

      &.running {
        border-color: var(--accent-fill);
        background: var(--accent-wash);
      }
    }

    .ignored {
      color: var(--quiet);
    }
  `,
})
export class ControllerPanel {
  protected readonly instrument = inject(Instrument);
  protected readonly selects = selects;

  protected readonly breath = computed((): Series[] => [
    { name: 'Breath', color: 'var(--series-1)', values: this.instrument.controller()?.breathCurve ?? [] },
  ]);
  protected readonly bend = computed((): Series[] => [
    { name: 'Bend', color: 'var(--series-1)', values: this.instrument.controller()?.bendCurve ?? [] },
  ]);
  protected readonly breathNow = computed(() => this.raw('breath'));
  protected readonly bendNow = computed(() => {
    const raw = this.instrument.monitor().find((row) => row.input === 'Pitch bend')?.raw;
    return raw === undefined ? undefined : (raw / 8192 + 1) * 50;
  });
  protected readonly percent = (i: number) => `${i * 2 - 100} %`;

  private raw(route: string): number | undefined {
    return this.instrument.monitor().find((row) => row.used && row.route === route)?.raw;
  }

  protected number(key: string): number {
    return Number(this.instrument.controller()?.settings[key] ?? 0);
  }

  protected set(key: string, value: string | number | boolean): void {
    this.instrument.send({ type: 'controller.set', values: { [key]: value } });
  }

  protected send(type: string): void {
    // In the page nothing is heard, or measured, before sound has started.
    this.instrument.resume();
    this.instrument.send({ type });
  }
}
