import { Component, computed, inject } from '@angular/core';
import { Icon } from './icon';
import { Instrument, engines } from './instrument.service';
import { Nav } from './nav.service';
import { Play } from './play.service';

interface Station {
  name: string;
  /** What is there, or what is missing. */
  text: string;
  /** What to do about it, or a figure that tells it is well. */
  more: string;
  state: 'good' | 'waiting' | 'bad';
}

/** From the player to the ear, station by station: where it stops is where to look. */
@Component({
  selector: 'dw-signal-path',
  imports: [Icon],
  template: `
    <ol>
      @for (station of stations(); track station.name) {
        <li class="panel" [class]="station.state">
          <h3><i></i>{{ station.name }}<span class="hidden">: {{ words[station.state] }}</span></h3>
          <strong>{{ station.text }}</strong>
          <p class="hint">{{ station.more }}</p>
        </li>
      }
    </ol>
    @if (instrument.link() === 'page') {
      <div class="row">
        @if (!play.inputs().length) {
          <button class="primary" (click)="play.useMidi()"><dw-icon name="setup" />Use a MIDI controller</button>
        }
        <button (click)="hear()"><dw-icon name="start" />Play a test note</button>
        <span class="hint" role="status">{{ play.midi() }}</span>
      </div>
      <p class="hint">
        For a wind controller on stage, run dw-sound on a computer, a Raspberry Pi or a handheld: it answers faster
        than a browser can, and this page then controls it.
      </p>
    } @else {
      <div class="row">
        <button (click)="hear()"><dw-icon name="start" />Play a test note</button>
        <a class="button" [href]="nav.link('setup', 'controller')">How the controller is read</a>
      </div>
    }
  `,
  styles: `
    :host {
      display: grid;
      grid-template-columns: minmax(0, 1fr);
      gap: 0.8rem;
    }

    ol {
      display: grid;
      grid-template-columns: repeat(4, minmax(0, 1fr));
      gap: 1.25rem;
    }

    li {
      position: relative;
      gap: 0.25rem;
      overflow-wrap: anywhere;

      /* The way to the next one. */
      & + li::before {
        content: '';
        position: absolute;
        inset: 1.6rem 100% auto auto;
        width: 1.25rem;
        height: 2px;
        background: var(--line-strong);
      }
    }

    h3 {
      display: flex;
      align-items: center;
      gap: 0.5rem;
      color: var(--quiet);
      font-size: var(--small);
      font-weight: 540;
    }

    i {
      width: 0.6rem;
      height: 0.6rem;
      border-radius: 50%;
      background: var(--live);
    }

    .waiting i {
      background: none;
      border: 2px solid var(--accent);
    }

    .bad {
      border-color: var(--alert);

      & i {
        background: var(--alert);
        border-radius: 0;
      }
    }

    strong {
      font-weight: 600;
    }

    @container main (width < 44rem) {
      ol {
        grid-template-columns: repeat(2, minmax(0, 1fr));
      }

      li:nth-child(3)::before {
        display: none;
      }
    }
  `,
})
export class SignalPath {
  protected readonly instrument = inject(Instrument);
  protected readonly nav = inject(Nav);
  protected readonly play = inject(Play);
  protected readonly words = { good: 'working', waiting: 'nothing yet', bad: 'needs attention' };

  protected readonly stations = computed((): Station[] => [this.controller(), this.breath(), this.sound(), this.output()]);

  private controller(): Station {
    const name = 'Controller';
    if (this.instrument.link() === 'page') {
      const inputs = this.play.inputs();
      return inputs.length
        ? { name, state: 'good', text: inputs.join(', '), more: 'Through the browser' }
        : { name, state: 'waiting', text: 'The keys of this page', more: 'Or a MIDI controller, once you allow it' };
    }
    const port = this.instrument.meters().midiPort;
    return port
      ? { name, state: 'good', text: port, more: 'Connected' }
      : { name, state: 'bad', text: 'None found', more: 'Plug it in or switch its Bluetooth on, then choose it below' };
  }

  private breath(): Station {
    const name = 'Breath';
    const row = this.instrument.monitor().find((r) => r.used && r.route === 'breath');
    if (row) {
      const now = this.instrument.input()?.breath ?? 0;
      return { name, state: 'good', text: `${now} of 127`, more: `Heard between ${row.low} and ${row.high}` };
    }
    const other = this.instrument.monitor().length > 0;
    return {
      name,
      state: 'waiting',
      text: 'Nothing yet',
      more: other
        ? 'Notes arrive but no breath: see where the breath comes from, under Controller'
        : 'Blow into the instrument, or press a key',
    };
  }

  private sound(): Station {
    const sound = this.instrument.sound();
    const volume = this.instrument.settings()?.volume ?? 0;
    return {
      name: 'Sound',
      state: volume ? 'good' : 'bad',
      text: sound?.title ?? '',
      more: volume ? `${engines[sound?.engine ?? '']}, volume ${volume}` : 'The volume is at 0',
    };
  }

  private output(): Station {
    const name = 'Output';
    const now = this.instrument.meters();
    if (this.instrument.link() === 'page') {
      return { name, state: 'good', text: 'This browser', more: 'On the output your device uses' };
    }
    const problem = this.instrument.devices()?.problem;
    if (!now.device || problem) return { name, state: 'bad', text: now.device || 'None', more: problem ?? 'Choose one below' };
    const ms = ((now.callbackFrames ?? 0) * 1000) / (now.sampleRate || 1);
    const drops = now.xruns ? `${now.xruns} dropouts` : 'no dropouts';
    return { name, state: now.xruns ? 'waiting' : 'good', text: now.device, more: `${ms.toFixed(1)} ms, ${drops}` };
  }

  protected hear(): void {
    this.instrument.resume();
    this.instrument.send({ type: 'audition' });
  }
}
