import { Component, computed, input, signal } from '@angular/core';

export interface Series {
  name: string;
  color: string;
  values: number[];
}

const WIDTH = 600;
const HEIGHT = 200;
const LEFT = 36;
const BOTTOM = 20;

/** Lines over a shared x axis, one y axis, with a crosshair that reads every series. */
@Component({
  selector: 'dw-line-chart',
  template: `
    <figure>
      <figcaption>
        <span>{{ title() }}</span>
        @if (series().length > 1) {
          @for (s of series(); track s.name) {
            <span class="key"><i [style.background]="s.color"></i>{{ s.name }}</span>
          }
        }
      </figcaption>
      <svg
        [attr.viewBox]="'0 0 ' + width + ' ' + height"
        role="img"
        [attr.aria-label]="title()"
        (pointermove)="point($event)"
        (pointerleave)="at.set(undefined)"
      >
        @for (tick of ticks(); track tick.value) {
          <line class="grid" [attr.x1]="left" [attr.x2]="width" [attr.y1]="tick.y" [attr.y2]="tick.y" />
          <text [attr.x]="left - 6" [attr.y]="tick.y + 4" text-anchor="end">{{ tick.value }}</text>
        }
        @for (tick of across(); track tick.x) {
          <text [attr.x]="tick.x" [attr.y]="height - 4" text-anchor="middle">{{ tick.label }}</text>
        }
        @for (line of lines(); track line.name) {
          <path [attr.d]="line.path" [style.stroke]="line.color" />
          @for (p of line.dots; track $index) {
            <circle [attr.cx]="p[0]" [attr.cy]="p[1]" r="3" [style.fill]="line.color" />
          }
        }
        @if (mark(); as mark) {
          <circle class="mark" [attr.cx]="mark.x" [attr.cy]="mark.y" r="5" />
        }
        @if (cursor(); as cursor) {
          <line class="cursor" [attr.x1]="cursor.x" [attr.x2]="cursor.x" y1="0" [attr.y2]="height - bottom" />
        }
      </svg>
      <p aria-live="polite">
        @if (cursor(); as cursor) {
          {{ cursor.label }}
          @for (v of cursor.values; track v.name) {
            <span class="key"><i [style.background]="v.color"></i>{{ v.name }} {{ v.value }}</span>
          }
        }
      </p>
    </figure>
  `,
  styles: `
    figcaption,
    p {
      display: flex;
      flex-wrap: wrap;
      gap: 0.2rem 1rem;
      font-size: var(--small);
      min-height: 1.3em;
    }

    p {
      color: var(--quiet);
      font-variant-numeric: tabular-nums;
    }

    .key {
      display: inline-flex;
      align-items: center;
      gap: 0.3rem;

      & i {
        width: 0.8rem;
        height: 0.2rem;
      }
    }

    svg {
      display: block;
      width: 100%;
      overflow: visible;
      touch-action: pan-y;
    }

    text {
      font-size: 11px;
      fill: var(--quiet);
    }

    path {
      fill: none;
      stroke-width: 2;
      stroke-linejoin: round;
    }

    .grid {
      stroke: var(--line);
    }

    .mark {
      fill: var(--ink);
      stroke: var(--panel);
      stroke-width: 2;
    }

    .cursor {
      stroke: var(--quiet);
    }
  `,
})
export class LineChart {
  readonly title = input.required<string>();
  readonly series = input.required<Series[]>();
  readonly floor = input(-60);
  readonly ceiling = input(0);
  readonly unit = input('dB');
  /** What position `i` on the x axis is called. */
  readonly label = input<(i: number) => string>((i) => `${i}`);
  readonly dots = input(false);
  /** The position on the first line that is in use now. */
  readonly marker = input<number>();

  protected readonly width = WIDTH;
  protected readonly height = HEIGHT;
  protected readonly left = LEFT;
  protected readonly bottom = BOTTOM;
  protected readonly at = signal<number | undefined>(undefined);

  private readonly length = computed(() => Math.max(2, ...this.series().map((s) => s.values.length)));

  private x(i: number): number {
    return LEFT + 4 + (i / (this.length() - 1)) * (WIDTH - LEFT - 8);
  }

  private y(v: number): number {
    const share = (v - this.floor()) / (this.ceiling() - this.floor());
    return (1 - Math.min(1, Math.max(0, share))) * (HEIGHT - BOTTOM - 8) + 4;
  }

  protected readonly ticks = computed(() =>
    [0, 1, 2, 3].map((n) => {
      const value = Math.round(this.floor() + (n / 3) * (this.ceiling() - this.floor()));
      return { value, y: this.y(value) };
    }),
  );

  protected readonly across = computed(() => {
    // Every position when there are few, else five.
    const count = this.length() <= 16 ? this.length() : 5;
    return Array.from({ length: count }, (_, n) => {
      const i = Math.round((n / (count - 1)) * (this.length() - 1));
      const x = Math.min(WIDTH - 14, this.x(i));
      return { x, label: this.label()(i) };
    });
  });

  protected readonly lines = computed(() =>
    this.series().map((s) => {
      const points = s.values.map((v, i) => [this.x(i), this.y(v)]);
      const path = points.map((p, i) => `${i ? 'L' : 'M'}${p[0].toFixed(1)} ${p[1].toFixed(1)}`);
      return { name: s.name, color: s.color, path: path.join(''), dots: this.dots() ? points : [] };
    }),
  );

  protected readonly mark = computed(() => {
    const [i, line] = [this.marker(), this.series()[0]];
    if (i === undefined || !line?.values.length) return undefined;
    const at = Math.min(line.values.length - 1, Math.max(0, Math.round(i)));
    return { x: this.x(at), y: this.y(line.values[at]) };
  });

  protected readonly cursor = computed(() => {
    const i = this.at();
    if (i === undefined) return undefined;
    const values = this.series()
      .filter((s) => i < s.values.length)
      .map((s) => ({ name: s.name, color: s.color, value: `${s.values[i]} ${this.unit()}` }));
    return { x: this.x(i), label: this.label()(i), values };
  });

  protected point(event: PointerEvent): void {
    const box = (event.currentTarget as SVGElement).getBoundingClientRect();
    const x = ((event.clientX - box.left) / box.width) * WIDTH;
    const i = Math.round(((x - LEFT - 4) / (WIDTH - LEFT - 8)) * (this.length() - 1));
    this.at.set(Math.min(this.length() - 1, Math.max(0, i)));
  }
}
