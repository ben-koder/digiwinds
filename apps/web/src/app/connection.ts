import { Component, computed, effect, inject, signal } from '@angular/core';
import { Instrument } from './instrument.service';

/** The web app's address for another device, and its QR code as rows of `0` and `1`. */
interface NetworkLink {
  address: string;
  url: string;
  code: string[];
}

const names = {
  connecting: 'Connecting…',
  page: 'The instrument is in this page',
  remote: 'Controlling dw-sound',
  lost: 'Not connected',
};

@Component({
  selector: 'dw-connection',
  template: `
    <h2>{{ names[instrument.link()] }}</h2>
    @if (instrument.link() === 'page') {
      <p class="hint">
        The instrument runs in this browser. Its presets are kept here; sounds you design and takes are gone when the
        page closes, unless you save them.
      </p>
    }
    @if (instrument.link() === 'remote') {
      <button (click)="toggle()" [attr.aria-expanded]="!!links()">Open on another device</button>
      @if (links(); as found) {
        @if (link(); as shown) {
          <div class="code">
            <svg [attr.viewBox]="shown.box" role="img" [attr.aria-label]="'QR code of ' + shown.address">
              <path [attr.d]="shown.path" />
            </svg>
            <div class="stack">
              <p>Scan this with a phone or tablet on the same network, or open <a [href]="shown.url">{{ shown.address }}</a>.</p>
              <p class="hint">Whoever has the code can change everything here.</p>
              @if (found.length > 1) {
                <button (click)="next()">Another address of this machine</button>
              }
            </div>
          </div>
        } @else {
          <p class="hint">{{ why() }}</p>
        }
      }
    }
    <details [open]="instrument.link() === 'lost'">
      <summary>{{ instrument.link() === 'page' ? 'Control a dw-sound instead' : 'Connect to a dw-sound' }}</summary>
      <form class="row fields" (submit)="connect($event, url.value, token.value)">
        <label class="field grow">Address <input #url [value]="instrument.home()" /></label>
        <label class="field grow">Token <input #token type="password" autocomplete="off" /></label>
        <button class="primary">Connect</button>
      </form>
      <p class="hint">
        dw-sound is the program that plays without a browser. Its token is in <code>control-token</code> in its
        configuration directory, and <code>dw-sound --web-link</code> prints a link that carries it.
      </p>
    </details>
    @if (instrument.link() !== 'page') {
      <button (click)="instrument.connect()">Play in this page instead</button>
    }
  `,
  styles: `
    :host {
      display: grid;
      grid-template-columns: minmax(0, 1fr);
      gap: 0.8rem;
    }

    button {
      justify-self: start;
    }

    details .hint {
      margin-top: 0.6rem;
    }

    .code {
      display: grid;
      grid-template-columns: minmax(0, 15rem) minmax(0, 24rem);
      gap: 1rem;
    }

    svg {
      width: 100%;
      background: white;
      fill: black;
      shape-rendering: crispedges;
    }

    @container main (width < 32rem) {
      .code {
        grid-template-columns: minmax(0, 1fr);
      }
    }
  `,
})
export class Connection {
  protected readonly instrument = inject(Instrument);
  protected readonly names = names;
  protected readonly links = signal<NetworkLink[] | undefined>(undefined);
  protected readonly why = signal('');
  private readonly at = signal(0);

  protected readonly link = computed(() => {
    const links = this.links() ?? [];
    const shown = links[this.at() % links.length];
    if (!shown) return undefined;
    const dark = shown.code.flatMap((row, y) =>
      [...row].map((cell, x) => (cell === '1' ? `M${x} ${y}h1v1h-1z` : '')),
    );
    // A code needs a light border of four cells.
    const size = shown.code.length + 8;
    return { ...shown, path: dark.join(''), box: `-4 -4 ${size} ${size}` };
  });

  constructor() {
    // Another connection may be to a dw-sound that has another address, or none.
    effect(() => {
      if (this.instrument.link() !== 'remote') this.links.set(undefined);
    });
  }

  protected next(): void {
    this.at.update((n) => n + 1);
  }

  /** Kept only while it is shown: it carries the token. */
  protected async toggle(): Promise<void> {
    if (this.links()) return this.links.set(undefined);
    this.why.set('');
    const links = await this.instrument
      .request({ type: 'network.links' })
      .catch((error: Error) => this.why.set(error.message));
    if (!links && !this.why()) {
      this.why.set('This dw-sound listens to this machine only. Start it with --lan to allow other devices.');
    } else if (!this.why()) {
      this.why.set('This machine has no address on a local network.');
    }
    this.links.set((links as NetworkLink[] | null | undefined) ?? []);
  }

  protected connect(event: Event, url: string, token: string): void {
    event.preventDefault();
    void this.instrument.control(url, token.trim());
  }
}
