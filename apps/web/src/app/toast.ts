import { Component, effect, inject } from '@angular/core';
import { Icon } from './icon';
import { Instrument } from './instrument.service';

const SHOWN_MS = 7000;

/** What the instrument has to say in passing. */
@Component({
  selector: 'dw-toast',
  imports: [Icon],
  template: `
    @if (instrument.message(); as text) {
      <div class="notice" [class.bad]="instrument.failed()" [attr.role]="instrument.failed() ? 'alert' : 'status'">
        <span>{{ text }}</span>
        <button class="icon plain" aria-label="Close this message" (click)="instrument.tell('')">
          <dw-icon name="close" />
        </button>
      </div>
    }
  `,
  styles: `
    .notice {
      flex-wrap: nowrap;
      margin: 0.75rem;
      max-width: 40rem;
      padding-block: 0.3rem;
      border: 1px solid var(--accent-fill);
      box-shadow: 0 0.5rem 1.5rem rgb(0 0 0 / 0.35);

      &.bad {
        border-color: var(--alert);
      }
    }
  `,
})
export class Toast {
  protected readonly instrument = inject(Instrument);

  constructor() {
    effect((done) => {
      if (!this.instrument.message()) return;
      const timer = setTimeout(() => this.instrument.tell(''), SHOWN_MS);
      done(() => clearTimeout(timer));
    });
  }
}
