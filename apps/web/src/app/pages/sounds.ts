import { Component, computed, inject, signal } from '@angular/core';
import { Icon } from '../icon';
import { Instrument, engines } from '../instrument.service';
import { Nav } from '../nav.service';
import { LibraryEntry } from '../protocol';

/** Everything there is to play, by instrument; the versions of the one that plays beside it. */
@Component({
  selector: 'dw-sounds-page',
  imports: [Icon],
  template: `
    <section class="list-of">
      <div class="row">
        <input
          class="grow"
          type="search"
          placeholder="Find a sound"
          aria-label="Find a sound"
          [value]="query()"
          (input)="query.set($any($event.target).value)"
        />
        <div class="segments" role="group" aria-label="Made by">
          <button [attr.aria-pressed]="!engine()" (click)="engine.set('')">All</button>
          @for (id of present(); track id) {
            <button [attr.aria-pressed]="engine() === id" (click)="engine.set(id)">{{ engines[id] }}</button>
          }
        </div>
      </div>
      <ul>
        @for (family of found(); track family.id) {
          <li>
            <button [attr.aria-current]="family.id === current()?.id || null" (click)="choose(family.first)">
              <strong>{{ family.title }}</strong>
              <span>{{ family.made }}</span>
            </button>
          </li>
        } @empty {
          <li class="hint">Nothing is called that.</li>
        }
      </ul>
    </section>
    @if (instrument.sound(); as sound) {
      <section class="panel detail" aria-label="The sound">
        <div>
          <p class="hint">{{ engines[sound.engine] }}</p>
          <h2>{{ sound.title }}</h2>
        </div>
        <div class="row">
          <button class="primary" (click)="hear()"><dw-icon name="start" />Hear it</button>
          <button (click)="design()"><dw-icon name="design" />{{ instrument.design() ? 'Go to the design' : 'Design from this' }}</button>
        </div>
        @if (sound.pending) {
          <div class="notice">
            <span>The new sound waits for a rest.</span>
            <button (click)="instrument.send({ type: 'switchNow' })">Switch now</button>
            <button (click)="instrument.send({ type: 'cancelSwitch' })">Keep the old one</button>
          </div>
        }
        @if ((current()?.sounds ?? []).length > 1) {
          <div class="versions" role="group" aria-label="Versions of this instrument">
            <h3>Versions</h3>
            @for (entry of current()?.sounds; track entry.id) {
              <button class="chip" [attr.aria-pressed]="entry.id === sound.instrument" (click)="choose(entry)">
                {{ engines[entry.engine] }}{{ variant(entry) }}
              </button>
            }
          </div>
        }
        @if (sound.about.origin || sound.about.credits || sound.about.license) {
          <details [open]="wide">
            <summary>About this sound</summary>
          <dl>
            @if (sound.about.origin) {
              <dt>Made from</dt>
              <dd>{{ sound.about.origin }}</dd>
            }
            @if (sound.about.credits) {
              <dt>Credits</dt>
              <dd>{{ sound.about.credits }}</dd>
            }
            @if (sound.about.license) {
              <dt>Licence</dt>
              <dd>{{ sound.about.license }}</dd>
            }
          </dl>
          </details>
        }
        @if (instrument.settings(); as settings) {
          <label class="check wish">
            <input
              type="checkbox"
              [checked]="settings.autoAudition"
              (change)="instrument.send({ type: 'autoAudition', on: $any($event.target).checked })"
            />
            Hear each sound when it is chosen
          </label>
        }
      </section>
    }
  `,
  styles: `
    :host {
      display: grid;
      grid-template-columns: minmax(0, 1fr) minmax(15rem, 22rem);
      gap: 1rem;
      align-items: start;
    }

    .list-of {
      display: grid;
      grid-template-columns: minmax(0, 1fr);
      gap: 0.8rem;
    }

    .row .grow {
      flex: 1 1 10rem;
    }

    .segments {
      overflow-x: auto;
      max-width: 100%;
    }

    ul {
      display: grid;
      grid-template-columns: repeat(auto-fill, minmax(min(100%, 14rem), 1fr));
      gap: 0.5rem;

      & button {
        width: 100%;
        min-height: 3.4rem;
        flex-direction: column;
        align-items: start;
        justify-content: center;
        gap: 0;
        text-align: start;
        background: var(--panel);

        & strong {
          font-size: 0.9375rem;
          font-weight: 600;
        }

        & span {
          color: var(--quiet);
          font-size: var(--tiny);
          font-weight: 400;
        }

        &[aria-current] {
          background: var(--accent-wash);
          border-color: var(--accent-fill);
          box-shadow: inset 0 0 0 1px var(--accent-fill);
        }
      }
    }

    .detail {
      position: sticky;
      top: 0;

      & h2 {
        font-size: 1.375rem;
        font-stretch: 108%;
      }
    }

    .versions {
      display: flex;
      flex-wrap: wrap;
      gap: 0.4rem;

      & h3 {
        width: 100%;
      }
    }

    dl {
      display: grid;
      gap: 0.1rem;
      font-size: var(--small);
      overflow-wrap: anywhere;
    }

    dt {
      color: var(--quiet);
    }

    dd + dt {
      margin-top: 0.4rem;
    }

    @container main (width < 40rem) {
      :host {
        grid-template-columns: minmax(0, 1fr);
      }

      .detail {
        position: static;
        order: -1;
      }

      /* It is among the preferences too. */
      .wish {
        display: none;
      }
    }
  `,
})
export class SoundsPage {
  protected readonly instrument = inject(Instrument);
  private readonly nav = inject(Nav);
  protected readonly engines = engines;
  protected readonly wide = innerWidth >= 640;
  protected readonly query = signal('');
  protected readonly engine = signal('');

  protected readonly present = computed(() => {
    const present = new Set(this.instrument.library().map((e) => e.engine));
    return Object.keys(engines).filter((id) => present.has(id));
  });

  protected readonly current = computed(() => {
    const id = this.instrument.sound()?.instrument;
    return this.instrument.families().find((family) => family.sounds.some((e) => e.id === id));
  });

  /** The instruments that fit the search, each with the version to begin with and who makes it. */
  protected readonly found = computed(() => {
    const [words, engine] = [this.query().toLowerCase().split(/\s+/), this.engine()];
    return this.instrument.families().flatMap(({ id, title, sounds: all }) => {
      const sounds = engine ? all.filter((e) => e.engine === engine) : all;
      const text = sounds.map((e) => `${e.title} ${e.name}`).join(' ').toLowerCase();
      if (!sounds.length || !words.every((word) => text.includes(word))) return [];
      const made = [...new Set(all.map((e) => engines[e.engine] ?? e.engine))].join(', ');
      return [{ id, title, first: sounds.find((e) => !e.version) ?? sounds[0], made }];
    });
  });

  /** What sets a version apart: "fine" of "Flute (fine)". */
  protected variant(entry: LibraryEntry): string {
    const [, words] = /\(([^)]*)\)$/.exec(entry.title) ?? [];
    return words ? `, ${words}` : '';
  }

  protected choose(entry: LibraryEntry): void {
    this.instrument.resume();
    this.instrument.send({ type: 'instrument', id: entry.id });
  }

  protected hear(): void {
    this.instrument.resume();
    this.instrument.send({ type: 'audition' });
  }

  protected design(): void {
    if (!this.instrument.design()) this.instrument.send({ type: 'design.open' });
    this.nav.go('design');
  }
}
