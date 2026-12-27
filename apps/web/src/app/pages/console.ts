import { Component, DestroyRef, ElementRef, afterNextRender, inject, signal, viewChild } from '@angular/core';
import { Icon } from '../icon';
import { TerminalView } from '../terminal-view';

/** The keyboard console of dw-sound, over the whole page or the whole screen. */
@Component({
  selector: 'dw-console-page',
  imports: [Icon, TerminalView],
  host: { '[class.full]': 'full()', '(document:fullscreenchange)': 'followed()' },
  template: `
    <div class="bar">
      <p class="hint">The console of dw-sound, for keys and gamepads. F1 shows its help.</p>
      <button class="chip icon plain" aria-label="Smaller text" title="Smaller text" [disabled]="zoom() <= 0.7" (click)="zoom.set(zoom() / 1.15)">
        <small>A</small>
      </button>
      <button class="chip icon plain" aria-label="Larger text" title="Larger text" [disabled]="zoom() >= 2" (click)="zoom.set(zoom() * 1.15)">A</button>
      <button class="chip" (click)="toggle()">
        <dw-icon [name]="full() ? 'shrink' : 'enlarge'" />{{ full() ? 'Exit full screen' : 'Full screen' }}
      </button>
    </div>
    <dw-terminal [zoom]="zoom()" />
  `,
  styles: `
    :host {
      flex: 1;
      display: grid;
      grid-template: auto minmax(0, 1fr) / minmax(0, 1fr);
      min-height: 0;
      background: var(--screen);
    }

    /* Also where the browser has no full screen to give: then it fills the page. */
    :host(.full) {
      position: fixed;
      inset: 0;
      z-index: 5;
    }

    .bar {
      display: flex;
      align-items: center;
      gap: 0.3rem;
      padding: 0.3rem 0.6rem 0.3rem 1rem;
      background: var(--panel);
      border-bottom: 1px solid var(--line);

      & button {
        flex: none;
      }

      & .hint {
        margin-inline-end: auto;
        overflow: hidden;
        white-space: nowrap;
        text-overflow: ellipsis;
      }
    }
  `,
})
export class ConsolePage {
  private readonly host = inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;
  private readonly terminal = viewChild.required(TerminalView);
  protected readonly full = signal(false);
  protected readonly zoom = signal(1);

  constructor() {
    afterNextRender(() => this.terminal().focus());
    inject(DestroyRef).onDestroy(() => document.fullscreenElement && void document.exitFullscreen());
  }

  protected async toggle(): Promise<void> {
    if (this.full()) {
      if (document.fullscreenElement) await document.exitFullscreen();
      this.full.set(false);
    } else {
      this.full.set(true);
      await this.host.requestFullscreen?.().catch(() => undefined);
      // Escape is a key of the console; held down it still leaves the full screen.
      const { keyboard } = navigator as { keyboard?: { lock?(keys: string[]): Promise<void> } };
      if (document.fullscreenElement) await keyboard?.lock?.(['Escape']).catch(() => undefined);
    }
    this.terminal().focus();
  }

  protected followed(): void {
    if (!document.fullscreenElement) this.full.set(false);
  }
}
