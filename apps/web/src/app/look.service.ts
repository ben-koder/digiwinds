import { Service, computed, effect, signal } from '@angular/core';

export const looks = [
  { id: 'dark', name: 'Dark' },
  { id: 'light', name: 'Light' },
  { id: 'system', name: 'As the device' },
];

/** Dark or light. Dark unless chosen otherwise: on a stage a white page is a lamp. */
@Service()
export class Look {
  readonly chosen = signal(localStorage.getItem('look') ?? 'dark');
  private readonly device = matchMedia('(prefers-color-scheme: dark)');
  private readonly deviceDark = signal(this.device.matches);
  readonly dark = computed(() => (this.chosen() === 'system' ? this.deviceDark() : this.chosen() !== 'light'));

  constructor() {
    this.device.addEventListener('change', () => this.deviceDark.set(this.device.matches));
    effect(() => {
      document.documentElement.dataset['look'] = this.chosen();
      localStorage.setItem('look', this.chosen());
    });
  }
}
