import { Component, computed, inject } from '@angular/core';
import { DesignerApi } from './api';
import { Connection } from './connection';
import { Icon } from './icon';
import { Instrument, engines } from './instrument.service';
import { Keys } from './keys';
import { Look } from './look.service';
import { Wake } from './wake.service';
import { Nav, pages } from './nav.service';
import { AdjustPage } from './pages/adjust';
import { ConsolePage } from './pages/console';
import { DesignPage } from './pages/design';
import { ListenPage } from './pages/listen';
import { PlayPage } from './pages/play';
import { SetupPage } from './pages/setup';
import { SoundsPage } from './pages/sounds';
import { Play, typing } from './play.service';
import { Player } from './player';
import { PresetBook } from './presets.service';
import { Setting } from './setting';
import { Toast } from './toast';

/** The frame around every page: where to go, what sounds, and the controls needed at any moment. */
@Component({
  selector: 'dw-root',
  imports: [
    AdjustPage,
    Connection,
    ConsolePage,
    DesignPage,
    Icon,
    Keys,
    ListenPage,
    PlayPage,
    Player,
    Setting,
    SetupPage,
    SoundsPage,
    Toast,
  ],
  host: { '(document:keydown)': 'key($event)' },
  template: `
    <nav aria-label="Pages">
      <a class="mark" [href]="nav.link('play')">
        <svg viewBox="0 0 32 32" aria-hidden="true"><path d="M4 16C12 16 16 7 28 6v20C16 25 12 16 4 16z" /></svg>
        <span>DigiWinds</span>
      </a>
      @for (page of pages; track page.id) {
        <a [href]="nav.link(page.id)" [attr.aria-current]="page === nav.page() ? 'page' : null">
          <dw-icon [name]="page.icon" />
          <span>{{ page.name }}</span>
        </a>
      }
    </nav>

    <header>
      <h1>{{ nav.page().name }}</h1>
      @if (instrument.sound(); as sound) {
        @if (nav.page().id !== 'play') {
          <a class="now" [href]="nav.link('play')" title="Back to playing">
            <b>{{ sound.title }}</b>
            <span>{{ engines[sound.engine] }}</span>
          </a>
        }
        <div class="tools">
          @if (instrument.parts().length > 1) {
            <div class="segments" role="group" aria-label="Part to control">
              @for (part of instrument.parts(); track part) {
                <button [attr.aria-pressed]="part === instrument.part()" (click)="instrument.part.set(part)">
                  Part {{ part }}
                </button>
              }
            </div>
          }
          @if (instrument.settings(); as settings) {
            @if (nav.page().id !== 'play') {
            <dw-setting
              class="volume inline"
              label="Volume"
              [max]="100"
              [value]="settings.volume"
              (changed)="instrument.send({ type: 'volume', value: $event })"
            />
            }
            <button
              class="icon record"
              [attr.aria-pressed]="settings.recording"
              [attr.aria-label]="settings.recording ? 'Stop recording' : 'Record a take'"
              [title]="settings.recording ? 'Stop recording' : 'Record a take'"
              (click)="record(!settings.recording)"
            >
              <dw-icon [name]="settings.recording ? 'stop' : 'record'" />
            </button>
          }
          <button class="icon" aria-label="Silence everything" title="Silence everything" (click)="silence()">
            <dw-icon name="silence" />
          </button>
          <button
            class="icon"
            aria-label="Keys to play on"
            title="Keys to play on"
            [attr.aria-pressed]="play.keys()"
            (click)="play.showKeys(!play.keys())"
          >
            <dw-icon name="piano" />
          </button>
          <a class="link" [href]="nav.link('setup', 'connection')" [title]="connection()">
            <i></i><span>{{ connection() }}</span>
          </a>
        </div>
      }
    </header>
    <div class="breath" aria-hidden="true">
      <i [style.scale]="(instrument.input()?.breath ?? 0) / 127 + ' 1'"></i>
      <b [style.inset-inline-start.%]="((instrument.settings()?.breathFloor ?? 0) / 127) * 100"></b>
    </div>

    <main [class.whole]="instrument.sound() && nav.page().id === 'console'">
      @if (instrument.sound()) {
        <dw-player />
        @switch (nav.page().id) {
          @case ('sounds') {
            <dw-sounds-page />
          }
          @case ('adjust') {
            <dw-adjust-page />
          }
          @case ('listen') {
            <dw-listen-page />
          }
          @case ('design') {
            <dw-design-page />
          }
          @case ('setup') {
            <dw-setup-page />
          }
          @case ('console') {
            <dw-console-page />
          }
          @default {
            <dw-play-page />
          }
        }
      } @else if (instrument.link() === 'lost') {
        <div class="lost stack">
          <h2>Not connected</h2>
          <p class="error" role="alert">{{ instrument.message() }}</p>
          <dw-connection />
        </div>
      } @else {
        <p class="lost hint" role="status">Starting the instrument …</p>
      }
    </main>
    @if (instrument.sound()) {
      <dw-toast />
      <dw-keys [hidden]="!play.keys()" />
    }
  `,
  styles: `
    :host {
      position: relative;
      display: grid;
      grid-template:
        'nav header' 3.25rem
        'nav breath' auto
        'nav main' minmax(0, 1fr)
        'nav keys' auto
        / 4.75rem minmax(0, 1fr);
      height: 100dvh;
      overflow: hidden;
    }

    nav {
      grid-area: nav;
      display: flex;
      flex-direction: column;
      background: var(--panel);
      border-inline-end: 1px solid var(--line);

      & a {
        flex: 0 1 4.5rem;
        display: flex;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        gap: 0.2rem;
        color: var(--quiet);
        font-size: var(--tiny);
        font-weight: 540;
        text-decoration: none;
        border-inline-start: 3px solid transparent;
        border-inline-end: 3px solid transparent;

        &:hover {
          color: var(--ink);
        }

        &:focus-visible {
          outline-offset: -2px;
        }

        &[aria-current] {
          color: var(--accent);
          background: var(--accent-wash);
          border-inline-start-color: var(--accent-fill);
        }
      }

      & .mark {
        display: none;
      }
    }

    .mark svg {
      width: 1.6rem;
      height: 1.6rem;
      fill: var(--accent-fill);
    }

    header {
      grid-area: header;
      display: flex;
      align-items: center;
      gap: 0.9rem;
      padding-inline: 1rem 0.6rem;
      background: var(--panel);
    }

    h1 {
      flex: none;
    }

    .now {
      min-width: 0;
      overflow: hidden;
      white-space: nowrap;
      text-overflow: ellipsis;
      color: var(--quiet);
      font-size: 0.875rem;
      text-decoration: none;

      & b {
        margin-inline-end: 0.5rem;
        color: var(--ink);
        font-weight: 540;
      }
    }

    .tools {
      display: flex;
      align-items: center;
      gap: 0.4rem;
      margin-inline-start: auto;
    }

    .volume {
      display: none;
      width: 14rem;
      margin-inline-end: 0.6rem;
    }

    .record {
      color: var(--alert);

      &[aria-pressed='true'] {
        background: var(--alert);
        border-color: var(--alert);
        color: var(--page);
      }
    }

    .link {
      display: flex;
      align-items: center;
      gap: 0.45rem;
      min-height: var(--control);
      padding-inline: 0.6rem;
      color: var(--quiet);
      font-size: var(--small);
      white-space: nowrap;
      text-decoration: none;

      & i {
        width: 0.5rem;
        height: 0.5rem;
        border-radius: 50%;
        background: var(--live);
      }
    }

    /* The breath, along the whole width: seen from the corner of an eye. */
    .breath {
      grid-area: breath;
      position: relative;
      height: 4px;
      background: var(--line);

      & i {
        position: absolute;
        inset: 0;
        background: var(--live);
        transform-origin: left;
      }

      & b {
        position: absolute;
        inset-block: 0;
        width: 2px;
        background: var(--quiet);
      }
    }

    main {
      grid-area: main;
      overflow-y: auto;
      display: flex;
      flex-direction: column;
      gap: var(--gap);
      padding: 1rem;
      container: main / inline-size;
      /* What is reached by keyboard is not hidden behind a bar at the bottom. */
      scroll-padding-block: 1rem 5rem;

      &.whole {
        padding: 0;
        gap: 0;
        overflow: hidden;
      }
    }

    .lost {
      width: min(34rem, 100%);
      margin: 6vh auto;
    }

    dw-toast {
      grid-area: main;
      place-self: end center;
      z-index: 2;
    }

    dw-keys {
      grid-area: keys;
    }

    @media (width >= 60rem) {
      .volume {
        display: block;
      }
    }

    /* Room for the names beside the pictures. */
    @media (width >= 70rem) and (height >= 34rem) {
      :host {
        grid-template-columns: 11.5rem minmax(0, 1fr);
      }

      nav a {
        flex: none;
        flex-direction: row;
        justify-content: start;
        gap: 0.75rem;
        height: 2.75rem;
        padding-inline: 0.9rem;
        font-size: 0.9375rem;
      }

      nav .mark {
        display: flex;
        height: calc(3.25rem + 4px);
        margin-bottom: 0.6rem;
        gap: 0.6rem;
        color: var(--ink);
        font-size: 1.0625rem;
        font-weight: 680;
        font-stretch: 112%;
      }
    }

    /* Upright on a phone: the pages along the thumb. */
    @media (width < 40rem) and (orientation: portrait) {
      :host {
        grid-template:
          'header' 3.25rem
          'breath' auto
          'main' minmax(0, 1fr)
          'keys' auto
          'nav' auto
          / minmax(0, 1fr);
      }

      nav {
        flex-direction: row;
        border: 0;
        border-top: 1px solid var(--line);
        padding-bottom: env(safe-area-inset-bottom);

        & a {
          flex: 1 1 0;
          height: 3.4rem;
          border: 0;
          border-top: 3px solid transparent;
          font-size: 0.6875rem;

          &[aria-current] {
            border-top-color: var(--accent-fill);
          }
        }
      }

      main {
        padding: 0.75rem;
      }

      header {
        padding-inline-start: 0.75rem;
      }

      .now span,
      .link span {
        display: none;
      }
    }
  `,
})
export class App {
  protected readonly instrument = inject(Instrument);
  protected readonly nav = inject(Nav);
  protected readonly play = inject(Play);
  private readonly presets = inject(PresetBook);
  protected readonly pages = pages;
  protected readonly engines = engines;

  protected readonly connection = computed(
    () => ({ connecting: 'Connecting …', page: 'In this page', remote: 'dw-sound', lost: 'Not connected' })[
      this.instrument.link()
    ],
  );

  constructor() {
    inject(Look);
    inject(Wake);
    inject(DesignerApi).publish();
    void this.instrument.start();
  }

  protected record(on: boolean): void {
    this.instrument.resume();
    this.instrument.send({ type: 'record', on });
  }

  protected silence(): void {
    this.play.silence();
    this.instrument.send({ type: 'reset' });
  }

  /** The digits are the presets, wherever nothing is being typed. */
  protected key(event: KeyboardEvent): void {
    const digit = /^(?:Digit|Numpad)(\d)$/.exec(event.code)?.[1];
    if (digit !== undefined && !event.repeat && !typing(event)) this.presets.press(+digit);
  }
}
