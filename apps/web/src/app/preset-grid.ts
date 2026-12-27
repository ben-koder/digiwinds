import { Component, inject, signal, viewChild } from '@angular/core';
import { save } from './files';
import { Icon } from './icon';
import { PresetEditor } from './preset-editor';
import { PresetBook } from './presets.service';
import { Preset } from './protocol';

/** The settings of a tile, short enough to be read in passing. */
const glides: Record<string, string> = {
  off: 'no glide',
  autoCc5: 'glide',
  cc65Gate: 'glide by switch',
  always: 'always glide',
};

/** The presets as buttons for a hurried finger, and the way to make them. */
@Component({
  selector: 'dw-preset-grid',
  imports: [Icon, PresetEditor],
  template: `
    <div class="head">
      <h2>Presets</h2>
      @if (!editing() && presets.changed() && presets.current(); as preset) {
        <span class="hint">Changed since {{ preset.name }}</span>
        <button class="chip" (click)="presets.update(preset.id)">Update it</button>
      }
      <span class="push"></span>
      <button class="primary" (click)="capture()"><dw-icon name="capture" />Capture</button>
      <button [attr.aria-pressed]="editing()" (click)="editing.set(!editing())">
        @if (editing()) {
          Done
        } @else {
          <dw-icon name="edit" />Edit
        }
      </button>
    </div>
    @if (editing()) {
      <div class="notice">
        <span class="grow">Press a preset to edit it.</span>
        @for (way of ways; track way.id) {
          <span class="step">
            {{ way.name }}
            <button
              class="chip"
              [attr.aria-pressed]="presets.state()?.learning === way.id"
              [title]="'The button or pedal for the ' + way.name.toLowerCase() + ' preset'"
              (click)="presets.learn(way.id)"
            >
              {{
                presets.state()?.learning === way.id
                  ? 'Press it now …'
                  : ((way.forward ? presets.state()?.nextText : presets.state()?.previousText) ?? 'Learn MIDI')
              }}
            </button>
            @if (way.forward ? presets.state()?.next : presets.state()?.previous) {
              <button
                class="chip icon plain"
                [attr.aria-label]="'No button for the ' + way.name.toLowerCase() + ' preset'"
                (click)="presets.clearStep(way.forward)"
              >
                <dw-icon name="close" />
              </button>
            }
          </span>
        }
        <button class="chip" (click)="download()">Save file</button>
        <button class="chip" (click)="file.click()">Open file</button>
        <input #file type="file" hidden accept=".json,application/json" (change)="open(file)" />
      </div>
    }
    @if (presets.state()?.removed; as name) {
      <div class="notice">
        <span>{{ name }} was deleted.</span>
        <button class="chip" (click)="presets.restoreRemoved()"><dw-icon name="undo" />Bring it back</button>
      </div>
    }
    <ol>
      @for (preset of presets.list(); track preset.id) {
        <li>
          <button
            class="tile"
            [class.editing]="editing()"
            [attr.aria-current]="preset.id === presets.current()?.id || null"
            (click)="editing() ? editor().edit(preset.id) : presets.use(preset.id)"
          >
            <span class="top">
              @if (preset.key !== null) {
                <span class="keycap">{{ preset.key }}</span>
              }
              @if (preset.midiText) {
                <span class="badge">{{ preset.midiText }}</span>
              }
              @if (editing()) {
                <dw-icon class="push" name="edit" />
              } @else if (preset.id === presets.current()?.id && presets.changed()) {
                <span class="push changed">changed</span>
              }
            </span>
            <strong>{{ preset.name }}</strong>
            <span class="what">{{ summary(preset) }}</span>
          </button>
        </li>
      } @empty {
        <li class="empty hint">
          Set the sound, effects and glide as you want them, then press Capture. One press brings them back.
        </li>
      }
    </ol>
    <dw-preset-editor />
  `,
  styles: `
    :host {
      display: grid;
      grid-template-rows: auto;
      grid-auto-rows: auto;
      align-content: start;
      gap: 0.75rem;
      container-type: inline-size;
    }

    ol {
      display: grid;
      grid-template-columns: repeat(auto-fill, minmax(min(9rem, 46%), 1fr));
      grid-auto-rows: minmax(clamp(6.25rem, 16dvh, 9rem), auto);
      gap: 0.6rem;

      & .empty {
        grid-column: 1 / -1;
      }
    }

    .step {
      display: flex;
      align-items: center;
      gap: 0.4rem;
    }

    .tile {
      display: grid;
      grid-template-rows: 1.5rem auto 1fr;
      place-content: normal;
      place-items: start stretch;
      gap: 0.3rem;
      width: 100%;
      height: 100%;
      padding: 0.6rem 0.7rem;
      text-align: start;
      background: var(--panel);
      border-radius: var(--radius);

      & strong {
        font-size: 1.0625rem;
        font-weight: 640;
        line-height: 1.2;
        overflow-wrap: anywhere;
      }

      &:active {
        background: var(--raised);
      }

      &[aria-current] {
        background: var(--accent-wash);
        border-color: var(--accent-fill);
        box-shadow: inset 0 0 0 1px var(--accent-fill);
      }

      &[aria-current] .keycap {
        background: var(--accent-fill);
        border-color: var(--accent-fill);
        color: var(--on-accent);
      }

      &.editing {
        border-style: dashed;
        border-color: var(--line-strong);
      }
    }

    .top {
      display: flex;
      align-items: center;
      gap: 0.4rem;

      & dw-icon {
        width: 1rem;
        height: 1rem;
      }
    }

    .what,
    .changed {
      color: var(--quiet);
      font-size: var(--tiny);
      font-weight: 400;
      line-height: 1.35;
    }

    .changed {
      color: var(--accent);
    }
  `,
})
export class PresetGrid {
  protected readonly presets = inject(PresetBook);
  protected readonly editing = signal(false);
  protected readonly editor = viewChild.required(PresetEditor);
  protected readonly ways = [
    { id: 'previous', name: 'Previous', forward: false },
    { id: 'next', name: 'Next', forward: true },
  ];

  /** Only what it changes, in few words; the editor tells them all in full. */
  protected summary({ texts, settings, name }: Preset): string {
    const { mode } = (settings.glide === '*' ? {} : settings.glide) as { mode?: string };
    const lower = (text: string | null) => text && text[0].toLowerCase() + text.slice(1);
    const told = [
      texts.sound === name ? texts.engine : texts.sound,
      texts.effects === "Sound's own" ? 'own effects' : lower(texts.effects),
      mode && (glides[mode] ?? mode),
      texts.bend && `bend ${lower(texts.bend)}`,
      texts.tuning,
      texts.volume && `volume ${texts.volume}`,
      texts.octave && (texts.octave === 'On' ? 'octave below' : 'no octave below'),
    ].filter(Boolean);
    return told.join('\u00a0· ').replace(/^[a-z]/, (c) => c.toUpperCase()) || 'Changes nothing yet';
  }

  protected async capture(): Promise<void> {
    const id = await this.presets.capture();
    if (id) this.editor().edit(id, true);
  }

  protected download(): void {
    save('digiwinds-presets.json', 'application/json', this.presets.file());
  }

  protected async open(input: HTMLInputElement): Promise<void> {
    const file = input.files?.[0];
    input.value = '';
    if (!file || !confirm(`Replace the presets here with those in ${file.name}?`)) return;
    this.presets.loadText(await file.text(), file.name);
  }
}
