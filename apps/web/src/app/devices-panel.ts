import { Component, computed, effect, inject, signal, untracked } from '@angular/core';
import { Instrument } from './instrument.service';
import { Command } from './protocol';

/** What `dw-sound` can use, as `devices.list` answers. */
interface Found {
  hosts: { name: string; outputs: string[] }[];
  defaultHost: string;
  midi: { id: string; name: string }[];
  buffers: number[];
  rates: number[];
}

/** The output, its buffer and the controller of a `dw-sound`. The instrument in the page has none. */
@Component({
  selector: 'dw-devices',
  template: `
    @if (instrument.devices(); as devices) {
      @let now = instrument.meters();
      <section class="panel">
        <div class="head">
          <h2>Devices</h2>
          <button class="chip push" (click)="look()">Look again</button>
        </div>
        @for (version of [instrument.refusals() + drawn() + (devices.problem ?? '')]; track version) {
          <div class="choices">
            @if ((found()?.hosts ?? []).length > 1) {
              <label class="field">
                Audio system
                <select (change)="set({ host: $any($event.target).value, output: '' })">
                  <option value="" [selected]="!devices.settings.host">
                    Default ({{ found()?.defaultHost }})
                  </option>
                  @for (host of found()?.hosts; track host.name) {
                    <option [value]="host.name" [selected]="host.name === devices.settings.host">
                      {{ host.name }}
                    </option>
                  }
                </select>
              </label>
            }
            <label class="field">
              Output
              <select (change)="set({ output: $any($event.target).value })">
                <option value="" [selected]="!devices.settings.output">Automatic</option>
                @for (name of outputs(); track name) {
                  <option [value]="name" [selected]="name === devices.settings.output">{{ name }}</option>
                }
              </select>
            </label>
            <label class="field">
              Buffer
              <select (change)="set({ buffer: +$any($event.target).value })">
                @for (frames of buffers(); track frames) {
                  <option [value]="frames" [selected]="frames === devices.settings.buffer">
                    {{ frames ? frames + ' frames' : 'Automatic' }}
                  </option>
                }
              </select>
            </label>
            <label class="field">
              Controller
              <select (change)="set({ midi: $any($event.target).value })">
                @for (port of ports(); track port.id) {
                  <option [value]="port.id" [selected]="port.id === devices.settings.midi">{{ port.name }}</option>
                }
              </select>
            </label>
          </div>
        }
        @if (devices.problem ?? devices.note ?? problem(); as text) {
          <p class="error" role="alert">{{ text }}</p>
        }
        @if (now.sampleRate) {
          <dl>
            <div><dt>Buffer in use</dt><dd>{{ now.callbackFrames }} frames, {{ milliseconds() }} ms</dd></div>
            <div><dt>Rate</dt><dd>{{ now.sampleRate }} Hz</dd></div>
            <div><dt>Time used</dt><dd>{{ now.peakLoadPercent }} %</dd></div>
            <div><dt>Dropouts</dt><dd [class.error]="now.xruns">{{ now.xruns }}</dd></div>
          </dl>
        }
        <p class="hint">
          Automatic starts with a small buffer and takes a larger one where the output needs it. A size you
          choose is kept, so you can hear where the limit is: watch the dropouts.
        </p>
      </section>
    }
  `,
  styles: `
    .choices {
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(min(100%, 13rem), 1fr));
      gap: 0.8rem;
    }

    dl {
      display: flex;
      flex-wrap: wrap;
      gap: 0.4rem 2rem;
      font-variant-numeric: tabular-nums;
    }

    dt {
      color: var(--quiet);
      font-size: var(--small);
    }

    dd.error {
      font-size: inherit;
    }
  `,
})
export class DevicesPanel {
  protected readonly instrument = inject(Instrument);
  protected readonly found = signal<Found | undefined>(undefined);
  protected readonly problem = signal<string | undefined>(undefined);
  /** Counts the lists drawn: a new one, like a refused choice, must show what is in use again. */
  protected readonly drawn = signal(0);

  /** The choices, with the one in use even if it is not there now. */
  protected readonly outputs = computed(() => {
    const { settings } = this.instrument.devices() ?? {};
    const host = settings?.host || this.found()?.defaultHost;
    const names = this.found()?.hosts.find((h) => h.name === host)?.outputs ?? [];
    return settings?.output && !names.includes(settings.output) ? [settings.output, ...names] : names;
  });

  protected readonly buffers = computed(() => {
    const used = this.instrument.devices()?.settings.buffer ?? 0;
    return [...new Set([0, ...(this.found()?.buffers ?? []), used])].sort((a, b) => a - b);
  });

  protected readonly ports = computed(() => {
    const used = this.instrument.devices()?.settings.midi ?? '';
    const ports = this.found()?.midi ?? [{ id: '', name: 'Automatic' }];
    return ports.some((p) => p.id === used) ? ports : [{ id: used, name: used }, ...ports];
  });

  protected readonly milliseconds = computed(() => {
    const { callbackFrames = 0, sampleRate = 1 } = this.instrument.meters();
    return ((callbackFrames * 1000) / sampleRate).toFixed(1);
  });

  constructor() {
    effect(() => {
      if (this.instrument.link() === 'remote') untracked(() => void this.look());
    });
  }

  protected async look(): Promise<void> {
    await this.ask({ type: 'devices.list' }, (found) => this.found.set(found as Found));
    this.drawn.update((n) => n + 1);
  }

  protected set(settings: Record<string, string | number>): Promise<void> {
    return this.ask({ type: 'devices.set', settings });
  }

  private async ask(command: Command, done: (value: unknown) => void = () => {}): Promise<void> {
    this.problem.set(undefined);
    await this.instrument
      .request(command)
      .then(done)
      .catch((error: Error) => this.problem.set(error.message));
  }
}
