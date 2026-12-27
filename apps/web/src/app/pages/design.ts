import { Component, inject } from '@angular/core';
import { Designer } from '../designer';
import { Icon } from '../icon';
import { Instrument } from '../instrument.service';

/** To build a sound: start from one there is, or from a file. */
@Component({
  selector: 'dw-design-page',
  imports: [Designer, Icon],
  template: `
    @if (instrument.design()) {
      <dw-designer />
    } @else {
      <section class="empty">
        <h2>Make a sound of your own</h2>
        <p class="hint">
          A design starts from a sound that exists. Every parameter can be changed while you play, compared by ear and
          by measure with the original or with a recording, and saved as a file.
        </p>
        <div class="row">
          <button class="primary" (click)="instrument.send({ type: 'design.open' })">
            <dw-icon name="design" />Start from {{ instrument.sound()?.title }}
          </button>
          <button (click)="file.click()">Open a sound file</button>
          <input #file type="file" hidden accept=".json,application/json" (change)="open(file)" />
        </div>
      </section>
    }
  `,
})
export class DesignPage {
  protected readonly instrument = inject(Instrument);

  protected async open(input: HTMLInputElement): Promise<void> {
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    try {
      this.instrument.send({ type: 'design.load', document: JSON.parse(await file.text()) });
    } catch {
      this.instrument.tell(`${file.name} is not a sound file.`, true);
    }
  }
}
