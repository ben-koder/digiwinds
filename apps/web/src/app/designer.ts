import { Component, computed, inject } from '@angular/core';
import { AnalysisPanel } from './analysis-panel';
import { save } from './files';
import { Icon } from './icon';
import { Instrument } from './instrument.service';
import { Nav } from './nav.service';
import { Parameters } from './parameters';
import { About } from './protocol';

const about: { key: keyof About; name: string; hint: string }[] = [
  { key: 'origin', name: 'Made from', hint: 'A sound, or recordings' },
  { key: 'credits', name: 'Credits', hint: 'Who made it' },
  { key: 'license', name: 'Licence', hint: 'For example CC-BY-4.0' },
];

@Component({
  selector: 'dw-designer',
  imports: [AnalysisPanel, Icon, Parameters],
  template: `
    @if (instrument.design(); as design) {
      <section class="panel bar">
        <div class="row fields">
          <label class="field grow">
            Name of the sound
            <input [value]="design.name" (change)="send('design.name', { name: $any($event.target).value })" />
          </label>
          <div class="field">
            You hear
            <div class="segments" role="group" aria-label="Which one plays">
              <button [attr.aria-pressed]="design.heard === 'original'" (click)="hear('original')">Original</button>
              <button [attr.aria-pressed]="design.heard === 'draft'" (click)="hear('draft')">Draft</button>
            </div>
          </div>
          <button class="primary" (click)="download(design.name, design.document)">Save file</button>
          <button (click)="file.click()">Open file</button>
          <input #file type="file" hidden accept=".json,application/json" (change)="open($event)" />
          <button (click)="send('design.close')">Close</button>
        </div>
        <div class="row">
          <p class="hint">From {{ design.original.name }} · {{ design.changed }} changed</p>
          <button class="chip" [disabled]="!design.changed" (click)="send('design.revert')">
            <dw-icon name="undo" />Undo all changes
          </button>
        </div>
      </section>
      <div class="tabs" role="navigation" aria-label="Design">
        @for (tab of tabs; track tab.id) {
          <a [href]="nav.link('design', tab.id)" [attr.aria-current]="tab.id === shown() ? 'page' : null">{{ tab.name }}</a>
        }
      </div>
      <!-- What was measured stays while another tab is open. -->
      <dw-parameters class="panel" [hidden]="shown() !== 'parameters'" />
      <dw-analysis [hidden]="shown() !== 'compare'" />
      @if (shown() === 'about') {
        <section class="panel columns">
          @for (field of about; track field.key) {
            <label class="field">
              {{ field.name }}
              <input
                maxlength="1000"
                [placeholder]="field.hint"
                [value]="design.about[field.key] ?? ''"
                (change)="describe(field.key, $any($event.target).value)"
              />
            </label>
          }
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

    [hidden] {
      display: none;
    }

    .bar .row {
      justify-content: start;
    }
  `,
})
export class Designer {
  protected readonly instrument = inject(Instrument);
  protected readonly nav = inject(Nav);
  protected readonly about = about;
  protected readonly tabs = [
    { id: 'parameters', name: 'Parameters' },
    { id: 'compare', name: 'Compare and measure' },
    { id: 'about', name: 'Origin and licence' },
  ];
  protected readonly shown = computed(() => this.nav.tab() || 'parameters');

  protected send(type: string, more: Record<string, unknown> = {}): void {
    this.instrument.send({ type, ...more });
  }

  protected describe(key: string, text: string): void {
    this.send('design.about', { values: { [key]: text } });
  }

  protected hear(side: string): void {
    this.instrument.resume();
    this.send('design.hear', { side });
  }

  protected download(name: string, document_: object): void {
    const file = `${name.toLowerCase().replace(/[^a-z0-9]+/g, '-')}.json`;
    save(file, 'application/json', `${JSON.stringify(document_, null, 2)}\n`);
  }

  protected async open(event: Event): Promise<void> {
    const input = event.target as HTMLInputElement;
    const file = input.files?.[0];
    if (!file) return;
    try {
      this.send('design.load', { document: JSON.parse(await file.text()) });
    } catch {
      this.instrument.tell(`${file.name} is not a sound file.`, true);
    }
    input.value = '';
  }
}
