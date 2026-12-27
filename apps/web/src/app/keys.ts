import { Component, DestroyRef, ElementRef, computed, inject, signal } from '@angular/core';
import { Icon } from './icon';
import { Instrument } from './instrument.service';
import { Play, typing } from './play.service';
import { Setting } from './setting';

/** Physical key codes from C up, so the layout of the letters does not matter. */
const codes = [
  'KeyA', 'KeyW', 'KeyS', 'KeyE', 'KeyD', 'KeyF', 'KeyT', 'KeyG', 'KeyY', 'KeyH', 'KeyU', 'KeyJ', 'KeyK',
];
const black = [1, 3, 6, 8, 10];
/** How wide a white key is at least, in pixels. */
const KEY = 44;

/** A keyboard to play on by touch, mouse or the computer's keys; hidden, the computer's keys still play. */
@Component({
  selector: 'dw-keys',
  imports: [Icon, Setting],
  host: {
    '(document:keydown)': 'down($event)',
    '(document:keyup)': 'up($event)',
    '(window:blur)': 'play.releaseAll()',
    '(document:visibilitychange)': 'play.hide()',
    '(window:pagehide)': 'play.silence()',
  },
  template: `
    <div class="side">
      <div class="row">
        <button class="icon" aria-label="An octave lower" title="An octave lower" [disabled]="lowest() <= 24" (click)="shift(-12)">
          <dw-icon name="left" />
        </button>
        <span class="number">C{{ lowest() / 12 - 1 }}</span>
        <button class="icon" aria-label="An octave higher" title="An octave higher" [disabled]="lowest() >= 84" (click)="shift(12)">
          <dw-icon name="right" />
        </button>
      </div>
      <dw-setting class="loudness" label="Loudness" [min]="10" [max]="100" [value]="play.loudness()" (changed)="louder($event)" />
    </div>
    <div
      class="keys"
      role="group"
      aria-label="Keys. Touched low they are loud, high they are soft. Slide to the next key to slur."
      (pointerdown)="touch($event)"
      (pointermove)="slide($event)"
      (pointerup)="lift($event)"
      (pointercancel)="lift($event)"
    >
      @for (key of keys(); track key.note) {
        <button
          tabindex="-1"
          [attr.data-note]="key.note"
          [attr.aria-label]="key.name"
          [class.black]="key.black"
          [class.sounding]="instrument.input()?.note === key.note"
          [style.grid-column]="key.column"
        >
          <span>{{ key.label }}</span>
          @if (key.octave) {
            <small>{{ key.name }}</small>
          }
        </button>
      }
    </div>
  `,
  styles: `
    :host {
      display: grid;
      grid-template-columns: auto minmax(0, 1fr);
      gap: 0.75rem;
      padding: 0.6rem 0.75rem;
      background: var(--panel);
      border-top: 1px solid var(--line);
    }

    :host([hidden]) {
      display: none;
    }

    .side {
      display: grid;
      align-content: space-between;
      width: 8.5rem;

      & .row {
        justify-content: space-between;
      }
    }

    /* Every white key is six columns wide, and a black one four, across the edge of two. */
    .keys {
      display: grid;
      grid-auto-columns: minmax(0, 1fr);
      height: clamp(5rem, 16dvh, 8.5rem);
      touch-action: none;
      user-select: none;

      & button {
        grid-row: 1;
        min-height: 0;
        flex-direction: column;
        justify-content: end;
        gap: 0;
        padding: 0 0 0.35rem;
        background: light-dark(#ffffff, #dedbd3);
        border: 1px solid light-dark(#b9bec2, #121416);
        border-top: 0;
        border-radius: 0 0 0.3rem 0.3rem;
        color: #41464b;
        font-size: var(--tiny);
        line-height: 1.2;
      }

      & small {
        color: #6d7378;
        font-size: 0.6875rem;
      }

      & .black {
        z-index: 1;
        height: 60%;
        background: #1c1f22;
        border-color: #0a0b0c;
        color: #c9ccce;
      }

      & .sounding {
        background: var(--live);
        color: #06211f;

        & small {
          color: inherit;
        }
      }
    }

    @media (hover: none) {
      .keys span {
        display: none;
      }
    }

    @media (width < 40rem) {
      :host {
        grid-template-columns: minmax(0, 1fr);
      }

      .side {
        display: flex;
        width: auto;
        align-items: center;
        gap: 1rem;
      }

      .loudness {
        flex: 1;
      }
    }
  `,
})
export class Keys {
  protected readonly instrument = inject(Instrument);
  protected readonly play = inject(Play);
  protected readonly lowest = signal(60);
  private readonly width = signal(innerWidth);

  /** From C to C, one octave or as many as there is room for. */
  protected readonly keys = computed(() => {
    const octaves = Math.min(3, Math.max(1, Math.floor(this.width() / KEY / 7.2)));
    return Array.from({ length: octaves * 12 + 1 }, (_, i) => {
      const note = this.lowest() + i;
      const step = i % 12;
      const white = 7 * Math.floor(i / 12) + step - black.filter((b) => b < step).length;
      const name = ['C', 'C♯', 'D', 'E♭', 'E', 'F', 'F♯', 'G', 'A♭', 'A', 'B♭', 'B'][step] + (Math.floor(note / 12) - 1);
      const isBlack = black.includes(step);
      return {
        note,
        name,
        black: isBlack,
        octave: step === 0,
        label: codes[i]?.slice(3) ?? '',
        column: isBlack ? `${white * 6 - 1} / span 4` : `${white * 6 + 1} / span 6`,
      };
    });
  });

  /** The note under each finger, and of each computer key: the octave may change meanwhile. */
  private readonly fingers = new Map<number, number>();
  private readonly pressed = new Map<string, number>();

  constructor() {
    const host = inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;
    const observer = new ResizeObserver(() => host.clientWidth && this.width.set(host.clientWidth - (innerWidth < 640 ? 24 : 170)));
    observer.observe(host);
    inject(DestroyRef).onDestroy(() => observer.disconnect());
  }

  protected shift(by: number): void {
    this.lowest.update((note) => note + by);
  }

  protected louder(loudness: number): void {
    this.play.loudness.set(loudness);
    this.play.shape(loudness);
  }

  /** The key at a place, and how far down it was touched, as a loudness. */
  private at({ clientX, clientY }: PointerEvent): { note: number; loudness: number } | undefined {
    const key = document.elementFromPoint(clientX, clientY)?.closest<HTMLElement>('dw-keys [data-note]');
    if (!key) return undefined;
    const { top, height } = key.getBoundingClientRect();
    return { note: +key.dataset['note']!, loudness: 30 + 70 * Math.min(1, Math.max(0, (clientY - top) / height)) };
  }

  protected touch(event: PointerEvent): void {
    const key = this.at(event);
    if (!key || event.button > 0) return;
    // So that the lifting is heard wherever it happens.
    (event.currentTarget as Element).setPointerCapture(event.pointerId);
    this.fingers.set(event.pointerId, key.note);
    this.play.press(key.note, key.loudness);
  }

  protected slide(event: PointerEvent): void {
    const from = this.fingers.get(event.pointerId);
    const key = from === undefined ? undefined : this.at(event);
    if (from === undefined || !key) return;
    if (key.note === from) return this.play.shape(key.loudness);
    this.fingers.set(event.pointerId, key.note);
    // The new key goes down before the old one comes up: a slur.
    this.play.press(key.note, key.loudness);
    this.play.release(from);
  }

  protected lift(event: PointerEvent): void {
    const note = this.fingers.get(event.pointerId);
    this.fingers.delete(event.pointerId);
    if (note !== undefined) this.play.release(note);
  }

  protected down(event: KeyboardEvent): void {
    const at = codes.indexOf(event.code);
    if (at < 0 || event.repeat || typing(event)) return;
    this.pressed.set(event.code, this.lowest() + at);
    this.play.press(this.lowest() + at);
  }

  protected up(event: KeyboardEvent): void {
    const note = this.pressed.get(event.code);
    this.pressed.delete(event.code);
    if (note !== undefined) this.play.release(note);
  }
}
