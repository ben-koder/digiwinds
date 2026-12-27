import { Component, computed, input, output } from '@angular/core';

/** One number to set: its name, its value and a slider. Every slider of the app is this one. */
@Component({
  selector: 'dw-setting',
  template: `
    <label>
      <span>{{ label() }}</span>
      <output>{{ value() }}{{ unit() }}</output>
      <input
        type="range"
        [min]="min()"
        [max]="max()"
        [value]="value()"
        [style.--at]="filled() + '%'"
        (input)="changed.emit(+$any($event.target).value)"
      />
    </label>
  `,
  styles: `
    :host {
      display: block;
      min-width: 0;
    }

    label {
      display: grid;
      grid-template-columns: 1fr auto;
      gap: 0.1rem 0.8rem;
      font-size: var(--small);
    }

    /* On one line, in a bar. */
    :host(.inline) label {
      grid-template-columns: auto minmax(0, 1fr) 1.7rem;
      align-items: center;

      & input {
        grid-area: 1 / 2;
      }
    }

    span {
      color: var(--quiet);
    }

    input {
      grid-column: 1 / -1;
    }
  `,
})
export class Setting {
  readonly label = input.required<string>();
  readonly value = input.required<number>();
  readonly min = input(0);
  readonly max = input(127);
  readonly unit = input('');
  readonly changed = output<number>();
  protected readonly filled = computed(
    () => (100 * (this.value() - this.min())) / (this.max() - this.min() || 1),
  );
}
