import { Component, computed, input } from '@angular/core';

/** Drawn on 24 by 24, in lines two wide. */
const drawn = {
  play: 'M3 8h11a3 3 0 1 0-3-3M3 12h15a3 3 0 1 1-3 3M3 16h7a2.5 2.5 0 1 1-2.5 2.5',
  sounds: 'M3 11v2M7.5 8v8M12 4v16M16.5 7v10M21 10v4',
  adjust: 'M5 4v7M5 16v4M12 4v3M12 12v8M19 4v9M19 18v2M2.5 13.5h5M9.5 9.5h5M16.5 15.5h5',
  listen: 'M4 15v-2a8 8 0 0 1 16 0v2M4 15h3v5H5.5A1.5 1.5 0 0 1 4 18.5zM20 15h-3v5h1.5a1.5 1.5 0 0 0 1.5-1.5z',
  design: 'M3 19c5 0 4-12.5 9-12.5S16 19 21 19M4.5 6.5h5.5M14 6.5h5.5',
  setup: 'M9 3v5M15 3v5M6 8h12v3.5a6 6 0 0 1-12 0zM12 17.5V21',
  console: 'M4 7l5 5-5 5M12 18h8',
  piano: 'M3 5h18v14H3zM9 14v5M15 14v5M7.5 5v9h3V5M13.5 5v9h3V5',
  volume: 'M4 9.5v5h3.5L12 18.5v-13L7.5 9.5zM15.5 9a4 4 0 0 1 0 6M18 6.5a8 8 0 0 1 0 11',
  silence: 'M4 9.5v5h3.5L12 18.5v-13L7.5 9.5zM16 9.5l5 5M21 9.5l-5 5',
  capture: 'M4 8.5V4h4.5M15.5 4H20v4.5M20 15.5V20h-4.5M8.5 20H4v-4.5M12 8.5v7M8.5 12h7',
  edit: 'M4 20l1-4.5L16 4.5l3.5 3.5L8.5 19zM13.5 7l3.5 3.5',
  close: 'M6 6l12 12M18 6L6 18',
  left: 'M15 5.5L8.5 12l6.5 6.5',
  right: 'M9 5.5l6.5 6.5L9 18.5',
  up: 'M5.5 15L12 8.5l6.5 6.5',
  enlarge: 'M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5',
  shrink: 'M9 4v5H4M20 9h-5V4M15 20v-5h5M4 15h5v5',
  undo: 'M8.5 6L4 10.5 8.5 15M4 10.5h10.5a5 5 0 0 1 0 10H11',
  plus: 'M12 5v14M5 12h14',
};

const filled = {
  start: 'M7.5 4.5l12 7.5-12 7.5z',
  stop: 'M6.5 6.5h11v11h-11z',
  record: 'M19 12a7 7 0 1 1-14 0 7 7 0 0 1 14 0z',
};

export type IconName = keyof typeof drawn | keyof typeof filled;

/** One picture of the app's own set, in the colour and with the size of the text around it. */
@Component({
  selector: 'dw-icon',
  template: `
    <svg viewBox="0 0 24 24" aria-hidden="true" [class.filled]="solid()">
      <path [attr.d]="path()" />
    </svg>
  `,
  styles: `
    :host {
      display: inline-block;
      flex: none;
      width: 1.25rem;
      height: 1.25rem;
    }

    svg {
      width: 100%;
      height: 100%;
      fill: none;
      stroke: currentcolor;
      stroke-width: 1.8;
      stroke-linecap: round;
      stroke-linejoin: round;
    }

    .filled {
      fill: currentcolor;
      stroke: none;
    }
  `,
})
export class Icon {
  readonly name = input.required<IconName>();
  protected readonly solid = computed(() => this.name() in filled);
  protected readonly path = computed(() => ({ ...drawn, ...filled })[this.name()]);
}
