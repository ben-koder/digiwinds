import {
  Component,
  DestroyRef,
  ElementRef,
  afterNextRender,
  computed,
  effect,
  inject,
  input,
  signal,
  untracked,
  viewChild,
} from '@angular/core';
import { Instrument } from './instrument.service';
import { Command } from './protocol';
import { Frame, Terminal } from './terminal';

/** The console is laid out for this many columns and rows, and has more where there is room. */
const COLS = 80;
const ROWS = 24;
/** The height of a line, and the width of a cell as good as every such font has it, in font sizes. */
const LINE = 1.25;
const CELL = 0.602;

function colour(value: string, fallback: string): string {
  if (value.startsWith('#')) return value;
  if (value) return `var(--ansi-${value})`;
  return fallback;
}

/** Symbols that may come from a fallback font, and so get a cell of their own. */
const ODD = /([^\x20-\x7e·\u2500-\u2501\u2503-\u259f])/u;

/** A run of cells as CSS. Reversed cells swap their colours, defaults included. */
function styled([text, fg, bg, style]: Frame['lines'][number][number]) {
  const reversed = (style & 4) !== 0;
  const css = {
    color: reversed ? colour(bg, 'var(--screen)') : colour(fg, ''),
    background: reversed ? colour(fg, 'var(--screen-ink)') : colour(bg, ''),
    bold: (style & 1) !== 0,
    dim: (style & 2) !== 0,
  };
  // Fixed widths, so that no glyph can shift the rest of its row.
  return text
    .split(ODD)
    .filter(Boolean)
    .map((piece) => ({ ...css, text: piece, cells: [...piece].length, tall: piece === '│', odd: ODD.test(piece) }));
}

@Component({
  selector: 'dw-terminal',
  template: `
    <div
      #screen
      class="screen"
      tabindex="0"
      role="application"
      aria-label="Console: F1 for its help, Tab leaves it"
      [style.font-size.px]="size()"
      (keydown)="key($event)"
      (pointerdown)="pointer('press', $event)"
      (pointermove)="drag($event)"
      (wheel)="wheel($event)"
    >
      <span #probe class="probe">0000000000</span>
      @for (line of lines(); track $index) {
        <div>
          @for (run of line; track $index) {
            <span
              [style.width.ch]="run.cells"
              [style.color]="run.color"
              [style.background]="run.background"
              [class.bold]="run.bold"
              [class.dim]="run.dim"
              [class.tall]="run.tall"
              [class.odd]="run.odd"
              >{{ run.text }}</span
            >
          }
        </div>
      }
    </div>
  `,
  styles: `
    :host {
      display: block;
      min-height: 0;
    }

    .screen {
      position: relative;
      height: 100%;
      overflow: hidden;
      background: var(--screen);
      color: var(--screen-ink);
      padding: 0.5rem;
      font-family: ui-monospace, 'DejaVu Sans Mono', monospace;
      line-height: 1.25;
      white-space: pre;
      user-select: none;
      touch-action: none;

      &:focus-visible {
        outline: none;
        box-shadow: inset 0 0 0 1px var(--accent);
      }
    }

    .probe {
      position: absolute;
      visibility: hidden;
    }

    .screen div span {
      display: inline-block;
    }

    .bold {
      font-weight: 700;
    }

    .dim {
      opacity: 0.6;
    }

    /* It may be wider than its cell, and the next one must not cut it. */
    .odd {
      position: relative;
      z-index: 1;
    }

    /* Upright lines meet, however much space the font leaves between rows. */
    .tall {
      scale: 1 1.25;
    }
  `,
})
export class TerminalView {
  /** How much larger than what shows the whole layout. */
  readonly zoom = input(1);
  protected readonly size = signal(14);
  private readonly instrument = inject(Instrument);
  private readonly screen = viewChild.required<ElementRef<HTMLElement>>('screen');
  private readonly probe = viewChild.required<ElementRef<HTMLElement>>('probe');
  private readonly terminal = signal<Terminal | undefined>(undefined);
  private readonly frame = signal<Frame | undefined>(undefined);
  protected readonly lines = computed(() =>
    (this.frame()?.lines ?? []).map((line) => line.flatMap(styled)),
  );

  constructor() {
    const destroyed = inject(DestroyRef);
    afterNextRender(() => {
      const observer = new ResizeObserver(() => this.fit());
      observer.observe(this.screen().nativeElement);
      destroyed.onDestroy(() => observer.disconnect());
      void Terminal.load().then((terminal) => {
        this.terminal.set(terminal);
        destroyed.onDestroy(
          this.instrument.follow((message) => {
            terminal.state(message);
            this.frame.set(terminal.frame());
          }),
        );
        this.fit();
      });
    });
    effect(() => {
      this.zoom();
      untracked(() => this.fit());
    });
  }

  private cell(): { width: number; height: number } {
    const box = this.probe().nativeElement.getBoundingClientRect();
    return { width: box.width / 10 || 8, height: box.height || 16 };
  }

  /** The size of the text that shows the whole layout, within what can be read. */
  private fit(): void {
    const { clientWidth, clientHeight } = this.screen().nativeElement;
    const [width, height] = [clientWidth - 16, clientHeight - 16];
    const whole = Math.min(width / COLS / CELL, height / ROWS / LINE);
    const size = Math.min(Math.max(whole, 10), 17) * this.zoom();
    this.size.set(Math.round(size * 2) / 2);
    // The cells are measured once they have that size.
    requestAnimationFrame(() => {
      const terminal = this.terminal();
      if (!terminal) return;
      const cell = this.cell();
      terminal.resize(Math.floor(width / cell.width), Math.floor(height / cell.height));
      this.frame.set(terminal.frame());
    });
  }

  focus(): void {
    this.screen().nativeElement.focus();
  }

  private act(commands: Command[]): void {
    this.instrument.resume();
    // The console chooses its own part and names it in each command.
    commands.forEach((command) => this.instrument.send(command));
    this.frame.set(this.terminal()?.frame());
  }

  protected key(event: KeyboardEvent): void {
    const terminal = this.terminal();
    // Tab and the browser's own shortcuts are left alone.
    if (!terminal || ['Tab', 'F11', 'F12'].includes(event.key) || event.metaKey || event.ctrlKey) return;
    // Alt and a digit is a preset, whatever character the two make.
    const digit = event.altKey && /^Digit(\d)$/.exec(event.code)?.[1];
    if (event.altKey && !digit) return;
    event.preventDefault();
    this.act(terminal.key(digit ? `Alt+${digit}` : event.key, false));
  }

  private at(event: MouseEvent): [number, number] {
    const box = this.screen().nativeElement.getBoundingClientRect();
    const { width, height } = this.cell();
    const col = Math.floor((event.clientX - box.left - 8) / width);
    const row = Math.floor((event.clientY - box.top - 8) / height);
    return [Math.max(col, 0), Math.max(row, 0)];
  }

  protected pointer(kind: 'press' | 'drag' | 'up' | 'down', event: MouseEvent): void {
    const terminal = this.terminal();
    if (terminal) this.act(terminal.pointer(kind, ...this.at(event)));
  }

  protected drag(event: PointerEvent): void {
    if (event.buttons === 1) this.pointer('drag', event);
  }

  protected wheel(event: WheelEvent): void {
    // Only a focused console takes the wheel; otherwise the page scrolls.
    if (document.activeElement !== this.screen().nativeElement) return;
    event.preventDefault();
    this.pointer(event.deltaY < 0 ? 'up' : 'down', event);
  }
}
