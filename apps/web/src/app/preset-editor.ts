import { Component, ElementRef, computed, effect, inject, signal, viewChild } from '@angular/core';
import { Icon } from './icon';
import { Instrument } from './instrument.service';
import { PresetBook } from './presets.service';
import { presetSettings } from './protocol';

/** One preset: its name, its shortcuts, and which settings it brings back or leaves alone. */
@Component({
  selector: 'dw-preset-editor',
  imports: [Icon],
  template: `
    <dialog #dialog aria-label="Preset" (close)="id.set('')" (click)="outside($event)">
      @if (preset(); as preset) {
        <form method="dialog" class="stack">
          <div class="row fields">
            <label class="field grow">
              {{ fresh() ? 'Captured as' : 'Name' }}
              <input
                #name
                maxlength="40"
                enterkeyhint="done"
                [value]="preset.name"
                (change)="presets.edit(preset.id, { name: $any($event.target).value })"
              />
            </label>
            <label class="field">
              Key
              <select (change)="setKey($any($event.target).value)">
                <option value="" [selected]="preset.key === null">None</option>
                @for (digit of digits; track digit) {
                  <option [value]="digit" [selected]="digit === preset.key">{{ digit }}{{ taken(digit) }}</option>
                }
              </select>
            </label>
            <div class="field">
              MIDI button or pedal
              <div class="row">
                <button type="button" [attr.aria-pressed]="learning()" (click)="presets.learn(preset.id)">
                  {{ learning() ? 'Press it now …' : (preset.midiText ?? 'Learn') }}
                </button>
                @if (preset.midi) {
                  <button type="button" class="icon plain" aria-label="No MIDI button" (click)="presets.edit(preset.id, { midi: null })">
                    <dw-icon name="close" />
                  </button>
                }
              </div>
            </div>
          </div>

          <fieldset>
            <legend>What it sets. What is off stays as it is when you use the preset.</legend>
            <ul class="list">
              @for (setting of settings; track setting.id) {
                @let text = preset.texts[setting.id];
                <li>
                  <label class="check">
                    <input
                      type="checkbox"
                      [checked]="text !== null"
                      (change)="presets.keep(preset.id, setting.id, $any($event.target).checked)"
                    />
                    <span class="name">{{ setting.name }}</span>
                    <span class="value" [class.any]="text === null">
                      {{ text ?? '* ' + (now()?.[setting.id] ?? '') }}
                      @if (text !== null && setting.id === 'sound') {
                        <small>{{ preset.texts.engine }}</small>
                      }
                    </span>
                  </label>
                </li>
              }
            </ul>
          </fieldset>
          @if (differs()) {
            <button type="button" class="take" (click)="presets.update(preset.id)">
              <dw-icon name="capture" />Take over the settings as they are now
            </button>
          }

          <div class="row foot">
            <button type="button" class="icon" aria-label="Earlier in the list" title="Earlier in the list" [disabled]="at() === 0" (click)="presets.move(preset.id, at() - 1)">
              <dw-icon name="left" />
            </button>
            <button type="button" class="icon" aria-label="Later in the list" title="Later in the list" [disabled]="at() === presets.list().length - 1" (click)="presets.move(preset.id, at() + 1)">
              <dw-icon name="right" />
            </button>
            <button type="button" class="danger plain" (click)="remove()">Delete</button>
            <button class="primary push">Done</button>
          </div>
        </form>
      }
    </dialog>
  `,
  styles: `
    dialog {
      width: 38rem;
    }

    form {
      padding: 1.1rem;
      gap: 0.9rem;
    }

    legend {
      padding: 0;
      margin-bottom: 0.2rem;
      color: var(--quiet);
      font-size: var(--small);
    }

    .list {
      display: grid;
      grid-template-columns: repeat(auto-fill, minmax(min(100%, 16rem), 1fr));
      column-gap: 1.5rem;

      & li {
        padding: 0;
        border-top: 1px solid var(--line);
      }

      & .check {
        flex: 1;
        min-width: 0;
      }
    }

    .name {
      flex: none;
    }

    .value {
      margin-inline-start: auto;
      min-width: 0;
      overflow: hidden;
      text-overflow: ellipsis;
      text-align: end;
      font-size: var(--small);

      & small {
        color: var(--quiet);
        font-size: var(--tiny);
      }

      &.any {
        color: var(--quiet);
        opacity: 0.75;
      }
    }

    .take {
      justify-self: start;
    }

    .foot {
      gap: 0.4rem;
    }
  `,
})
export class PresetEditor {
  protected readonly presets = inject(PresetBook);
  private readonly instrument = inject(Instrument);
  private readonly dialog = viewChild.required<ElementRef<HTMLDialogElement>>('dialog');
  private readonly name = viewChild<ElementRef<HTMLInputElement>>('name');

  protected readonly settings = presetSettings;
  protected readonly digits = [1, 2, 3, 4, 5, 6, 7, 8, 9, 0];
  protected readonly id = signal('');
  /** Just captured: its name is the first thing to change. */
  protected readonly fresh = signal(false);

  protected readonly at = computed(() => this.presets.list().findIndex((p) => p.id === this.id()));
  protected readonly preset = computed(() => this.presets.list()[this.at()]);
  protected readonly learning = computed(() => this.presets.state()?.learning === this.id());
  protected readonly now = computed(() => this.instrument.preset()?.now);
  /** Something it holds is set differently now. */
  protected readonly differs = computed(() => {
    const [texts, now] = [this.preset()?.texts, this.now()];
    return !!texts && !!now && presetSettings.some(({ id }) => texts[id] !== null && texts[id] !== now[id]);
  });

  constructor() {
    let named = '';
    effect(() => {
      const [id, field] = [this.id(), this.name()?.nativeElement];
      if (!id) named = '';
      if (!field || !id || named === id) return;
      named = id;
      if (this.fresh()) field.select();
    });
    // Deleted from somewhere else.
    effect(() => {
      if (this.id() && !this.preset()) this.dialog().nativeElement.close();
    });
  }

  edit(id: string, fresh = false): void {
    this.fresh.set(fresh);
    this.id.set(id);
    this.dialog().nativeElement.showModal();
  }

  protected taken(digit: number): string {
    const other = this.presets.list().find((p) => p.key === digit && p.id !== this.id());
    return other ? ` (now ${other.name})` : '';
  }

  protected setKey(value: string): void {
    this.presets.edit(this.id(), { key: value === '' ? null : +value });
  }

  protected remove(): void {
    this.presets.remove(this.id());
    this.dialog().nativeElement.close();
  }

  protected outside(event: MouseEvent): void {
    if (event.target === this.dialog().nativeElement) this.dialog().nativeElement.close();
  }
}
