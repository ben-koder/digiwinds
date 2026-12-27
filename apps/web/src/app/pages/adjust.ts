import { Component, computed, inject } from '@angular/core';
import { EffectsPanel } from '../effects-panel';
import { GlidePanel } from '../glide-panel';
import { Nav } from '../nav.service';
import { PresetBook } from '../presets.service';
import { TuningPanel } from '../tuning-panel';

/** To try settings out: everything a preset can hold beside the sound, in full. */
@Component({
  selector: 'dw-adjust-page',
  imports: [EffectsPanel, GlidePanel, TuningPanel],
  template: `
    <div class="tabs" role="navigation" aria-label="Settings">
      @for (tab of tabs; track tab.id) {
        <a [href]="nav.link('adjust', tab.id)" [attr.aria-current]="tab.id === shown() ? 'page' : null">{{ tab.name }}</a>
      }
    </div>
    @if (presets.changed() && presets.current(); as preset) {
      <div class="notice">
        <span>Changed since the preset {{ preset.name }}.</span>
        <button class="chip" (click)="presets.update(preset.id)">Update it</button>
        <button class="chip" (click)="presets.use(preset.id)">Go back to it</button>
      </div>
    }
    @switch (shown()) {
      @case ('glide') {
        <dw-glide />
      }
      @case ('tuning') {
        <dw-tuning />
      }
      @default {
        <dw-effects />
      }
    }
  `,
  styles: `
    :host {
      display: grid;
      grid-template-columns: minmax(0, 1fr);
      gap: 1rem;
    }
  `,
})
export class AdjustPage {
  protected readonly nav = inject(Nav);
  protected readonly presets = inject(PresetBook);
  protected readonly tabs = [
    { id: 'effects', name: 'Effects' },
    { id: 'glide', name: 'Glide and bend' },
    { id: 'tuning', name: 'Tuning' },
  ];
  protected readonly shown = computed(() => this.nav.tab() || 'effects');
}
