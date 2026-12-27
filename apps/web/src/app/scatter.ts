import { Component, computed, input, output, signal } from '@angular/core';

export interface Point {
  id: number;
  x: number;
  y: number;
  kind: 'draft' | 'best' | 'other';
  label: string;
}

const WIDTH = 600;
const HEIGHT = 260;
const LEFT = 48;
const BOTTOM = 36;
const TOP = 10;
const RIGHT = 12;

interface Axis {
  at: (value: number) => number;
  ticks: { value: string; at: number }[];
}

/** Round steps, so that ticks can be read. */
function axis(values: number[], from: number, to: number): Axis {
  let [low, high] = [Math.min(...values), Math.max(...values)];
  if (high - low < 1e-9) [low, high] = [low - 0.5, high + 0.5];
  const raw = (high - low) / 4;
  const power = 10 ** Math.floor(Math.log10(raw));
  const step = [1, 2, 5, 10].map((n) => n * power).find((n) => n >= raw)!;
  low = Math.floor(low / step) * step;
  high = Math.ceil(high / step) * step;
  const at = (value: number) => from + ((value - low) / (high - low)) * (to - from);
  const digits = Math.max(0, -Math.floor(Math.log10(step) + 1e-9));
  const count = Math.round((high - low) / step);
  const ticks = Array.from({ length: count + 1 }, (_, i) => low + i * step);
  return { at, ticks: ticks.map((v) => ({ value: v.toFixed(digits), at: at(v) })) };
}

/** One point per trial. A press picks the nearest; the table beside it serves the keyboard. */
@Component({
  selector: 'dw-scatter',
  template: `
    <figure>
      <figcaption>
        <span class="key"><svg viewBox="0 0 12 12"><rect class="draft" x="2.5" y="2.5" width="7" height="7" transform="rotate(45 6 6)" /></svg>Draft</span>
        @if (ranked()) {
          <span class="key"><svg viewBox="0 0 12 12"><circle class="best" cx="6" cy="6" r="4.5" /></svg>Nothing beats it on every comparison</span>
        }
        <span class="key"><svg viewBox="0 0 12 12"><circle class="other" cx="6" cy="6" r="4" /></svg>Variant</span>
      </figcaption>
      <svg
        [attr.viewBox]="'0 0 ' + width + ' ' + height"
        role="img"
        [attr.aria-label]="yLabel() + ' against ' + xLabel()"
        (pointermove)="near.set(nearest($event))"
        (pointerleave)="near.set(undefined)"
        (click)="pick($event)"
      >
        @for (tick of y().ticks; track tick.value) {
          <line class="grid" [attr.x1]="left" [attr.x2]="width - right" [attr.y1]="tick.at" [attr.y2]="tick.at" />
          <text [attr.x]="left - 6" [attr.y]="tick.at + 4" text-anchor="end">{{ tick.value }}</text>
        }
        @for (tick of x().ticks; track tick.value) {
          <text [attr.x]="tick.at" [attr.y]="height - 20" text-anchor="middle">{{ tick.value }}</text>
        }
        <text [attr.x]="(left + width) / 2" [attr.y]="height - 4" text-anchor="middle">{{ xLabel() }}</text>
        @for (p of placed(); track p.id) {
          @if (p.id === selected()) {
            <circle class="ring" [attr.cx]="p.cx" [attr.cy]="p.cy" r="10" />
          }
          @if (p.kind === 'draft') {
            <rect class="draft" [attr.x]="p.cx - 5" [attr.y]="p.cy - 5" width="10" height="10" [attr.transform]="p.turned" />
          } @else {
            <circle [class]="p.kind" [attr.cx]="p.cx" [attr.cy]="p.cy" [attr.r]="p.kind === 'best' ? 6 : 5" />
          }
        }
      </svg>
      <p aria-live="polite">{{ reading() }}</p>
    </figure>
  `,
  styles: `
    figure {
      container-type: inline-size;
    }

    figcaption {
      display: flex;
      flex-wrap: wrap;
      gap: 0.2rem 1rem;
      font-size: var(--small);
    }

    p {
      min-height: 1.3em;
      color: var(--quiet);
      font-size: var(--small);
      font-variant-numeric: tabular-nums;
    }

    .key {
      display: inline-flex;
      align-items: center;
      gap: 0.3rem;

      & svg {
        width: 0.9rem;
      }
    }

    figure > svg {
      display: block;
      width: 100%;
      overflow: visible;
      cursor: pointer;
      touch-action: pan-y;
    }

    text {
      font-size: 11px;
      fill: var(--quiet);
    }

    /* The drawing shrinks with the page; its text should stay readable. */
    @container (width < 30rem) {
      text {
        font-size: 17px;
      }
    }

    .grid {
      stroke: var(--line);
    }

    .best,
    .draft {
      stroke: var(--panel);
      stroke-width: 2;
    }

    .best {
      fill: var(--series-1);
    }

    .draft {
      fill: var(--series-2);
    }

    .other {
      fill: var(--panel);
      stroke: var(--quiet);
      stroke-width: 1.5;
    }

    .ring {
      fill: none;
      stroke: var(--ink);
      stroke-width: 1.5;
    }
  `,
})
export class Scatter {
  readonly points = input.required<Point[]>();
  readonly xLabel = input.required<string>();
  readonly yLabel = input.required<string>();
  readonly selected = input<number>();
  readonly picked = output<number>();

  protected readonly width = WIDTH;
  protected readonly height = HEIGHT;
  protected readonly left = LEFT;
  protected readonly right = RIGHT;
  protected readonly near = signal<number | undefined>(undefined);

  protected readonly x = computed(() => axis(this.points().map((p) => p.x), LEFT + 8, WIDTH - RIGHT));
  protected readonly y = computed(() => axis(this.points().map((p) => p.y), HEIGHT - BOTTOM, TOP));
  protected readonly ranked = computed(() => this.points().some((p) => p.kind === 'best'));

  protected readonly placed = computed(() => {
    const order = { other: 0, best: 1, draft: 2 };
    return this.points()
      .map((p) => {
        const [cx, cy] = [this.x().at(p.x), this.y().at(p.y)];
        return { ...p, cx, cy, turned: `rotate(45 ${cx} ${cy})` };
      })
      .sort((a, b) => order[a.kind] - order[b.kind]);
  });

  protected readonly reading = computed(() => {
    const id = this.near() ?? this.selected();
    return this.points().find((p) => p.id === id)?.label ?? '';
  });

  protected nearest(event: MouseEvent): number | undefined {
    const box = (event.currentTarget as SVGElement).getBoundingClientRect();
    const scale = WIDTH / box.width;
    const [x, y] = [(event.clientX - box.left) * scale, (event.clientY - box.top) * scale];
    const far = (p: { cx: number; cy: number }) => Math.hypot(p.cx - x, p.cy - y);
    const found = this.placed().reduce<{ id: number; far: number } | undefined>(
      (best, p) => (best && best.far <= far(p) ? best : { id: p.id, far: far(p) }),
      undefined,
    );
    return found && found.far < 40 ? found.id : undefined;
  }

  protected pick(event: MouseEvent): void {
    const id = this.nearest(event);
    if (id !== undefined) this.picked.emit(id);
  }
}
