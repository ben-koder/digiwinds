import { Component, computed, effect, inject, signal, untracked } from '@angular/core';
import { Icon } from './icon';
import { Instrument, engines } from './instrument.service';
import { Control, PartRoute, Routing } from './protocol';

/** Where a learned control goes in the draft. */
interface Learning {
  key: string;
  /** How many control changes each input had sent when learning began. */
  from: Record<string, number>;
  take: (control: Control) => void;
}

/** Which inputs and pedals play which part. Edited as a draft; the backend gets it whole. */
@Component({
  selector: 'dw-routing',
  imports: [Icon],
  template: `
    @if (instrument.routing(); as state) {
        @if (draft(); as routing) {
          <section class="panel">
          <h2>Inputs</h2>
          <label class="check">
            <input type="checkbox" [checked]="routing.enabled !== false" (change)="enable($any($event.target).checked)" />
            Play from these inputs instead of the one MIDI input of the device settings
          </label>
            @for (source of routing.sources; track $index) {
              <div class="row fields">
                <label class="field">
                  Name
                  <input [value]="source.id" (change)="rename($index, $any($event.target).value)" />
                </label>
                <label class="field grow">
                  MIDI input
                  <select (change)="setPort($index, $any($event.target).value)">
                    @for (port of portsWith(source.port); track port) {
                      <option [value]="port" [selected]="port === device(source.port).port">
                        {{ port === 'ble' ? 'Bluetooth' : port }}
                      </option>
                    }
                  </select>
                </label>
                @if (device(source.port).port === 'ble') {
                  <label class="field">
                    Part of its name
                    <input
                      placeholder="any"
                      [value]="device(source.port).name"
                      (change)="setPort($index, 'ble', $any($event.target).value)"
                    />
                  </label>
                }
                <span class="hint state" [class.error]="problem(source.id)">{{ status(source.id) }}</span>
                <button class="icon plain" (click)="removeSource($index)" [attr.aria-label]="'Remove input ' + source.id">
                  <dw-icon name="close" />
                </button>
              </div>
            }
            <div class="row">
              <button (click)="addSource()" [disabled]="!state.ports.length"><dw-icon name="plus" />Add an input</button>
              @if (!state.ports.length) {
                <span class="hint">This machine has no MIDI input now.</span>
              }
            </div>
          </section>

          @for (part of routing.parts; track $index; let i = $index) {
            <section class="panel">
              <div class="head">
                <h2>Part {{ i + 1 }}</h2>
                @if (i > 0) {
                  <button class="chip push" (click)="removePart(i)">Remove this part</button>
                }
              </div>
              <div class="row fields">
                <label class="field">
                  Played by
                  <select (change)="setPlayer(i, $any($event.target).value)">
                    @for (source of routing.sources; track source.id) {
                      <option [value]="source.id" [selected]="source.id === part.player">{{ source.id }}</option>
                    }
                  </select>
                </label>
                <label class="field">
                  Breath from
                  <select (change)="setBreath(i, $any($event.target).value)">
                    <option value="" [selected]="!part.breath">the same input</option>
                    @for (source of routing.sources; track source.id) {
                      @if (source.id !== part.player) {
                        <option [value]="source.id" [selected]="source.id === part.breath">{{ source.id }}</option>
                      }
                    }
                  </select>
                </label>
                @if (i > 0 && layered()) {
                  <span class="hint">Both parts sound from the same input.</span>
                }
              </div>

              <h3>Sounds</h3>
              <p class="hint">The part starts on the first, and a sound switch steps through them. Presets do more: they bring effects and glide along.</p>
              <ol class="list">
                @for (id of part.sounds; track $index; let at = $index) {
                  <li>
                    <span class="number">{{ at + 1 }}</span>
                    <span>{{ soundName(id) }}</span>
                    <button class="icon plain push" (click)="moveSound(i, at)" [disabled]="at === 0" [attr.aria-label]="'Move up ' + soundName(id)">
                      <dw-icon name="up" />
                    </button>
                    <button class="icon plain" (click)="removeSound(i, at)" [attr.aria-label]="'Remove ' + soundName(id)">
                      <dw-icon name="close" />
                    </button>
                  </li>
                } @empty {
                  <li class="hint">None: the part keeps the sound it has.</li>
                }
              </ol>
              <select class="add" aria-label="Add a sound" (change)="addSound(i, $any($event.target))">
                <option value="">Add a sound …</option>
                @for (group of instrument.groups(); track group.name) {
                  <optgroup [label]="group.name">
                    @for (entry of group.sounds; track entry.id) {
                      <option [value]="entry.id">{{ entry.title }}</option>
                    }
                  </optgroup>
                }
              </select>

              <h3>Pedals</h3>
              @for (pedal of pedals(part, i); track pedal.key) {
                <div class="row fields pedal">
                  <strong>{{ pedal.name }}</strong>
                  <label class="field">
                    From
                    <select (change)="pedal.change({ source: $any($event.target).value })">
                      @for (source of routing.sources; track source.id) {
                        <option [value]="source.id" [selected]="source.id === pedal.control.source">{{ source.id }}</option>
                      }
                    </select>
                  </label>
                  <label class="field">
                    CC
                    <input
                      type="number"
                      min="0"
                      max="119"
                      [value]="pedal.control.cc"
                      (change)="pedal.change({ cc: whole($any($event.target).value, 0, 119) })"
                    />
                  </label>
                  @if (pedal.semitones !== undefined) {
                    <label class="field">
                      Semitones
                      <input
                        type="number"
                        min="-24"
                        max="24"
                        step="0.5"
                        [value]="pedal.semitones"
                        (change)="pedal.change({ semitones: +$any($event.target).value || 0 })"
                      />
                    </label>
                  }
                  <button
                    [disabled]="!state.inputs.length"
                    [attr.aria-pressed]="learning()?.key === pedal.key"
                    (click)="learn(pedal.key, pedal.change)"
                  >
                    {{ learning()?.key === pedal.key ? 'Move it now …' : 'Learn' }}
                  </button>
                  <button class="icon plain" (click)="pedal.remove()" [attr.aria-label]="'Remove ' + pedal.name">
                    <dw-icon name="close" />
                  </button>
                </div>
              }
              <div class="row">
                <button (click)="addBend(i)" [disabled]="!routing.sources.length"><dw-icon name="plus" />Add a bend pedal</button>
                @if (!part.gain) {
                  <button (click)="set(i, 'gain', control(7))" [disabled]="!routing.sources.length"><dw-icon name="plus" />Add a volume pedal</button>
                }
                @if (!part.nextSound) {
                  <button (click)="set(i, 'nextSound', control(64))" [disabled]="!routing.sources.length"><dw-icon name="plus" />Add a sound switch</button>
                }
              </div>
            </section>
          }
          @if (routing.parts.length < 2) {
            <button class="lone" (click)="addPart()" [disabled]="!routing.sources.length">
              <dw-icon name="plus" />Add a second part
            </button>
          }
          <p class="hint">
            Learn takes the next control that moves, without blowing. It hears the inputs in use, so
            apply a new input first.
          </p>
          @if (stale()) {
            <p class="error">The routing was changed elsewhere. Discard your changes to see it.</p>
          }
          @if (refused()) {
            <p class="error" role="alert">{{ refused() }}</p>
          }
          <div class="row foot">
            <button class="primary" [disabled]="!touched() || busy()" (click)="apply()">Apply and save</button>
            <button [disabled]="!touched()" (click)="discard()">Discard changes</button>
            @if (state.file) {
              <span class="hint">Kept in {{ state.file }} and used at the next start.</span>
            }
          </div>
        } @else {
          <section class="empty">
            <h2>One player needs nothing here</h2>
            <p class="hint">
              Set this up for two players with a sound each, or for pedals that bend, set the volume or change the
              sound. A pedal that only calls a preset needs nothing here either: teach it to the preset.
            </p>
            <button class="primary" (click)="begin()">Set up players and pedals</button>
          </section>
        }
    }
  `,
  styles: `
    :host {
      display: grid;
      grid-template-columns: minmax(0, 1fr);
      gap: 1rem;
    }

    h3 {
      margin-top: 0.6rem;
    }

    .add,
    .lone {
      justify-self: start;
    }

    .field input:not([type='number']) {
      width: 9rem;
    }

    input[type='number'] {
      width: 5rem;
    }

    .state {
      display: flex;
      align-items: center;
      min-height: var(--control);
    }

    .pedal strong {
      width: 6rem;
      align-self: center;
    }

    /* The changes count only when they are applied: this stays in sight. */
    .foot {
      position: sticky;
      bottom: -1rem;
      margin: 0 -1rem -1rem;
      padding: 0.7rem 1rem;
      background: var(--page);
      border-top: 1px solid var(--line);
    }
  `,
})
export class RoutingPanel {
  protected readonly instrument = inject(Instrument);
  protected readonly draft = signal<Routing | undefined>(undefined);
  protected readonly touched = signal(false);
  protected readonly busy = signal(false);
  protected readonly refused = signal('');
  protected readonly learning = signal<Learning | undefined>(undefined);
  /** The backend's revision the draft started from. */
  private readonly seen = signal(-1);

  private readonly revision = computed(() => this.instrument.routing()?.revision);
  protected readonly stale = computed(() => this.touched() && this.revision() !== this.seen());

  protected readonly layered = computed(() => {
    const [first, second] = this.draft()?.parts ?? [];
    return !!second && first.player === second.player;
  });

  constructor() {
    // An untouched draft follows the backend.
    effect(() => {
      const revision = this.revision();
      if (revision === undefined || !untracked(this.touched)) untracked(() => this.discard());
    });
    effect(() => {
      const learning = this.learning();
      const moved = this.instrument
        .activity()
        .find((a) => a.count !== (learning?.from[a.id] ?? 0) && a.cc !== 2 && a.cc < 120);
      if (!learning || !moved) return;
      untracked(() => {
        this.learning.set(undefined);
        if (this.draft()?.sources.some((s) => s.id === moved.id)) {
          learning.take({ source: moved.id, cc: moved.cc });
        }
      });
    });
  }

  protected begin(): void {
    // The loopback every Linux has is hardly a player.
    const ports = this.freePorts().filter((port) => port !== 'ble' && !/through/i.test(port));
    const sources = ports.slice(0, 4).map((port, i) => ({ id: `input ${i + 1}`, port }));
    this.draft.set({ version: 1, sources, parts: [{ player: sources[0]?.id ?? '' }] });
    this.touched.set(true);
  }

  protected discard(): void {
    const state = this.instrument.routing();
    this.draft.set(state?.routing ? structuredClone(state.routing) : undefined);
    this.seen.set(state?.revision ?? -1);
    this.touched.set(false);
    this.refused.set('');
    this.learning.set(undefined);
  }

  protected async apply(): Promise<void> {
    const routing = structuredClone(this.draft());
    if (!routing) return;
    for (const part of routing.parts) {
      if (this.layered()) part.layer = true;
      else delete part.layer;
    }
    this.busy.set(true);
    this.refused.set('');
    try {
      await this.instrument.request({ type: 'routing.set', routing, revision: this.seen() });
      this.discard();
    } catch (error) {
      const why = error instanceof Error ? error.message : String(error);
      // In use although it could not be saved: show what is in use.
      if (why.startsWith('in use')) this.discard();
      this.refused.set(why);
    } finally {
      this.busy.set(false);
    }
  }

  private edit(change: (routing: Routing) => void): void {
    const next = structuredClone(this.draft());
    if (!next) return;
    change(next);
    this.draft.set(next);
    this.touched.set(true);
  }

  protected enable(on: boolean): void {
    this.edit((r) => (r.enabled = on));
  }

  // ---- inputs ----

  private freePorts(): string[] {
    const taken = this.draft()?.sources.map((s) => s.port) ?? [];
    return this.portsWith().filter((port) => port === 'ble' || !taken.includes(port));
  }

  /** The inputs to choose from; one that is not plugged in stays in the list. */
  protected portsWith(...also: string[]): string[] {
    const kept = also.map((port) => this.device(port).port);
    return [...new Set([...kept, ...(this.instrument.routing()?.ports.map((p) => p.match) ?? [])])];
  }

  /** `ble:<name>` is a Bluetooth device whose name has this in it, `ble` any. */
  protected device(port: string): { port: string; name: string } {
    const [, name] = /^ble(?::(.*))?$/.exec(port) ?? [];
    return /^ble(:|$)/.test(port) ? { port: 'ble', name: name ?? '' } : { port, name: '' };
  }

  private input(id: string) {
    return this.instrument.routing()?.inputs.find((i) => i.id === id);
  }

  protected problem(id: string): string | null {
    return this.input(id)?.problem ?? null;
  }

  protected status(id: string): string {
    const input = this.input(id);
    if (!input) return 'not in use yet';
    if (!input.port) return input.problem ?? '';
    const wanted = this.instrument.routing()?.routing?.sources.find((s) => s.id === id)?.port ?? '';
    return this.device(wanted).port === 'ble' ? `connected to ${input.port}` : 'connected';
  }

  protected setPort(at: number, port: string, name = ''): void {
    this.edit((r) => (r.sources[at].port = name.trim() ? `${port}:${name.trim()}` : port));
  }

  protected rename(at: number, name: string): void {
    const from = this.draft()?.sources[at].id;
    const id = name.trim();
    this.refused.set('');
    if (!id || this.draft()?.sources.some((s, i) => i !== at && s.id === id)) {
      this.refused.set('Every input needs a name of its own.');
      this.edit(() => undefined);
      return;
    }
    this.edit((r) => {
      r.sources[at].id = id;
      for (const part of r.parts) {
        if (part.player === from) part.player = id;
        if (part.breath === from) part.breath = id;
        for (const c of controls(part)) if (c.source === from) c.source = id;
      }
    });
  }

  protected addSource(): void {
    this.edit((r) => {
      const ports = [...this.freePorts(), ...this.portsWith()];
      let n = r.sources.length + 1;
      while (r.sources.some((s) => s.id === `input ${n}`)) n++;
      r.sources.push({ id: `input ${n}`, port: ports[0] });
      for (const part of r.parts) part.player ||= r.sources[0].id;
    });
  }

  /** What it controlled goes with it. */
  protected removeSource(at: number): void {
    this.edit((r) => {
      const [{ id }] = r.sources.splice(at, 1);
      for (const part of r.parts) {
        if (part.player === id) part.player = r.sources[0]?.id ?? '';
        if (part.breath === id || part.breath === part.player) delete part.breath;
        part.bend = part.bend?.filter((b) => b.source !== id);
        if (part.gain?.source === id) delete part.gain;
        if (part.nextSound?.source === id) delete part.nextSound;
      }
    });
  }

  // ---- parts ----

  protected set<K extends keyof PartRoute>(part: number, key: K, value: PartRoute[K]): void {
    this.edit((r) => (r.parts[part][key] = value));
  }

  protected setPlayer(part: number, id: string): void {
    this.edit(({ parts }) => {
      parts[part].player = id;
      if (parts[part].breath === id) delete parts[part].breath;
    });
  }

  protected setBreath(part: number, id: string): void {
    this.edit(({ parts }) => {
      if (id) parts[part].breath = id;
      else delete parts[part].breath;
    });
  }

  protected addPart(): void {
    this.edit((r) => {
      const free = r.sources.find((s) => r.parts.every((p) => p.player !== s.id));
      r.parts.push({ player: (free ?? r.sources[0]).id });
    });
  }

  protected removePart(at: number): void {
    this.edit((r) => r.parts.splice(at, 1));
  }

  protected soundName(id: string): string {
    const entry = this.instrument.library().find((e) => e.id === id);
    return entry ? `${entry.title} · ${engines[entry.engine] ?? entry.engine}` : id;
  }

  protected addSound(part: number, select: HTMLSelectElement): void {
    const id = select.value;
    select.value = '';
    if (id) this.edit((r) => (r.parts[part].sounds ??= []).push(id));
  }

  protected removeSound(part: number, at: number): void {
    this.edit((r) => r.parts[part].sounds?.splice(at, 1));
  }

  protected moveSound(part: number, at: number): void {
    this.edit((r) => {
      const sounds = r.parts[part].sounds ?? [];
      sounds.splice(at - 1, 0, ...sounds.splice(at, 1));
    });
  }

  // ---- pedals ----

  /** A new control, on an input that plays no part if there is one. */
  protected control(cc: number): Control {
    const { sources = [], parts = [] } = this.draft() ?? {};
    const free = sources.find((s) => parts.every((p) => p.player !== s.id));
    return { source: (free ?? sources[0]).id, cc };
  }

  protected addBend(part: number): void {
    const control = this.control(11);
    this.edit((r) => (r.parts[part].bend ??= []).push({ ...control, semitones: 2 }));
  }

  protected pedals(part: PartRoute, at: number) {
    const single = (key: 'gain' | 'nextSound', name: string, control: Control | undefined) =>
      control
        ? [
            {
              key: `${at}.${key}`,
              name,
              control,
              semitones: undefined as number | undefined,
              change: (to: Partial<Control>) =>
                this.edit((r) => Object.assign(r.parts[at][key] ?? {}, to)),
              remove: () => this.edit((r) => delete r.parts[at][key]),
            },
          ]
        : [];
    return [
      ...(part.bend ?? []).map((control, n) => ({
        key: `${at}.bend${n}`,
        name: 'Bend',
        control: control as Control,
        semitones: control.semitones as number | undefined,
        change: (to: Partial<Control & { semitones: number }>) =>
          this.edit((r) => Object.assign(r.parts[at].bend?.[n] ?? {}, to)),
        remove: () => this.edit((r) => r.parts[at].bend?.splice(n, 1)),
      })),
      ...single('gain', 'Volume', part.gain),
      ...single('nextSound', 'Next sound', part.nextSound),
    ];
  }

  protected learn(key: string, take: (control: Control) => void): void {
    const from = Object.fromEntries(this.instrument.activity().map((a) => [a.id, a.count]));
    this.learning.set(this.learning()?.key === key ? undefined : { key, from, take });
  }

  protected whole(text: string, low: number, high: number): number {
    return Math.min(high, Math.max(low, Math.round(+text) || 0));
  }
}

function controls(part: PartRoute): Control[] {
  return [...(part.bend ?? []), part.gain, part.nextSound].filter((c) => c !== undefined);
}
