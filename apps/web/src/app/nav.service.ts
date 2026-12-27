import { Service, computed, signal } from '@angular/core';
import { IconName } from './icon';

export interface Page {
  id: string;
  name: string;
  icon: IconName;
}

/** In the order of an evening: play, choose, shape, hear again, build, connect. */
export const pages: Page[] = [
  { id: 'play', name: 'Play', icon: 'play' },
  { id: 'sounds', name: 'Sounds', icon: 'sounds' },
  { id: 'adjust', name: 'Adjust', icon: 'adjust' },
  { id: 'listen', name: 'Listen', icon: 'listen' },
  { id: 'design', name: 'Design', icon: 'design' },
  { id: 'setup', name: 'Setup', icon: 'setup' },
  { id: 'console', name: 'Console', icon: 'console' },
];

/** Where the user is, kept in the address (`#/setup/controller`), so that Back works. */
@Service()
export class Nav {
  private readonly place = signal(read());
  readonly page = computed(() => {
    const [first] = this.place();
    return pages.find((page) => page.id === first) ?? pages[0];
  });
  /** The tab within the page, if one is named. */
  readonly tab = computed(() => this.place()[1] ?? '');

  constructor() {
    addEventListener('hashchange', () => this.place.set(read()));
  }

  link(page: string, tab = ''): string {
    return `${location.pathname}${location.search}#/${page}${tab && `/${tab}`}`;
  }

  go(page: string, tab = ''): void {
    location.hash = `/${page}${tab && `/${tab}`}`;
  }
}

function read(): string[] {
  return location.hash.startsWith('#/') ? location.hash.slice(2).split('/') : [];
}
