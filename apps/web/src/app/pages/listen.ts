import { Component, inject } from '@angular/core';
import { Nav } from '../nav.service';
import { PiecesPanel } from '../pieces-panel';
import { TakesPanel } from '../takes-panel';

/** To sit back: pieces that show the instruments, and what you recorded. */
@Component({
  selector: 'dw-listen-page',
  imports: [PiecesPanel, TakesPanel],
  template: `
    <div class="tabs" role="navigation" aria-label="What to hear">
      <a [href]="nav.link('listen')" [attr.aria-current]="nav.tab() ? null : 'page'">Pieces</a>
      <a [href]="nav.link('listen', 'takes')" [attr.aria-current]="nav.tab() ? 'page' : null">Your takes</a>
    </div>
    @if (nav.tab()) {
      <dw-takes />
    } @else {
      <dw-pieces />
    }
  `,
  styles: `
    :host {
      display: grid;
      grid-template-columns: minmax(0, 1fr);
      gap: 1rem;
    }
  `,
})
export class ListenPage {
  protected readonly nav = inject(Nav);
}
