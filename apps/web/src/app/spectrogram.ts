import { Component, ElementRef, effect, inject, input, signal, viewChild } from '@angular/core';
import { Look } from './look.service';
import { Spectrogram } from './studio.service';

const FLOOR = -80;

/** Level by time and pitch, one hue: the further from the background, the louder. */
@Component({
  selector: 'dw-spectrogram',
  template: `
    <figure>
      <figcaption>{{ title() }}</figcaption>
      <canvas
        #canvas
        role="img"
        [attr.aria-label]="'Spectrogram of ' + title()"
        (pointermove)="read($event)"
        (pointerleave)="reading.set('')"
      ></canvas>
      <p>{{ reading() || scale() }}</p>
    </figure>
  `,
  styles: `
    figcaption,
    p {
      font-size: var(--small);
    }

    p {
      color: var(--quiet);
      font-variant-numeric: tabular-nums;
    }

    canvas {
      display: block;
      width: 100%;
      height: 9rem;
      image-rendering: pixelated;
      border: 1px solid var(--line);
    }
  `,
})
export class SpectrogramView {
  readonly title = input.required<string>();
  readonly data = input.required<Spectrogram>();
  private readonly look = inject(Look);
  private readonly canvas = viewChild.required<ElementRef<HTMLCanvasElement>>('canvas');
  protected readonly reading = signal('');
  protected readonly scale = signal('');

  constructor() {
    effect(() => {
      const { columns, lowHz, highHz } = this.data();
      this.scale.set(`${lowHz} Hz at the bottom to ${Math.round(highHz / 1000)} kHz at the top`);
      const canvas = this.canvas().nativeElement;
      const bands = columns[0]?.length ?? 0;
      canvas.width = columns.length || 1;
      canvas.height = bands || 1;
      const context = canvas.getContext('2d');
      if (!context || !bands) return;
      const dark = this.look.dark();
      const [from, to] = dark ? [[18, 20, 22], [240, 205, 140]] : [[255, 255, 255], [92, 56, 4]];
      const image = context.createImageData(canvas.width, canvas.height);
      columns.forEach((column, x) =>
        column.forEach((db, band) => {
          const share = Math.min(1, Math.max(0, (db - FLOOR) / -FLOOR));
          const at = ((bands - 1 - band) * canvas.width + x) * 4;
          from.forEach((c, i) => (image.data[at + i] = c + (to[i] - c) * share));
          image.data[at + 3] = 255;
        }),
      );
      context.putImageData(image, 0, 0);
    });
  }

  protected read(event: PointerEvent): void {
    const { columns, lowHz, highHz, secondsPerColumn } = this.data();
    const box = (event.currentTarget as Element).getBoundingClientRect();
    const x = Math.floor(((event.clientX - box.left) / box.width) * columns.length);
    const share = 1 - (event.clientY - box.top) / box.height;
    const band = Math.floor(share * (columns[0]?.length ?? 0));
    const db = columns[x]?.[band];
    if (db === undefined) return;
    const hz = Math.round(lowHz * (highHz / lowHz) ** share);
    this.reading.set(`${(x * secondsPerColumn).toFixed(2)} s · ${hz} Hz · ${db} dB`);
  }
}
