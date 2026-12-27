import { Service, effect, signal } from '@angular/core';

/**
 * Keeps the screen from going to sleep while the page is shown: a player touches the controller,
 * not the screen. Browsers offer this only on HTTPS and `localhost`.
 */
@Service()
export class Wake {
  readonly possible = 'wakeLock' in navigator;
  readonly on = signal(localStorage.getItem('awake') !== 'off');
  private lock?: WakeLockSentinel;
  private asking = false;

  constructor() {
    effect(() => {
      localStorage.setItem('awake', this.on() ? 'on' : 'off');
      void this.apply(this.on());
    });
    // The browser lets go of the lock when the page is hidden, and may refuse one for a while
    // (battery saver): ask again on coming back and at the next touch.
    const again = () => void this.apply(this.on());
    document.addEventListener('visibilitychange', again);
    addEventListener('pointerdown', again);
  }

  private async apply(on: boolean): Promise<void> {
    if (!on) {
      await this.lock?.release();
      this.lock = undefined;
      return;
    }
    if (!this.possible || this.asking || document.hidden || (this.lock && !this.lock.released)) return;
    this.asking = true;
    try {
      this.lock = await navigator.wakeLock.request('screen');
    } catch {
      // Refused: the next touch asks again.
    } finally {
      this.asking = false;
    }
    // Switched off while the answer was on its way.
    if (!this.on()) await this.apply(false);
  }
}
