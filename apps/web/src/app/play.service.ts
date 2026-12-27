import { Service, computed, effect, inject, signal } from '@angular/core';
import { Instrument } from './instrument.service';
import { Nav } from './nav.service';

/** Typing in a field, in the console or in a dialog is not playing. */
export function typing(event: KeyboardEvent): boolean {
  const fields = 'input:not([type=range], [type=checkbox]), select, textarea, dw-terminal, dialog';
  return event.ctrlKey || event.metaKey || event.altKey || !!(event.target as Element).closest(fields);
}

/** Playing from the computer keyboard, the on-screen keys or a MIDI wind controller. */
@Service()
export class Play {
  private readonly instrument = inject(Instrument);
  private readonly nav = inject(Nav);
  private readonly held: number[] = [];
  /** Status and note of what a MIDI input holds. */
  private readonly heldByMidi = new Map<string, number[]>();

  /** How loud the computer keyboard plays, in percent. */
  readonly loudness = signal(60);
  /** What the browser's MIDI access found, in words; empty before it was asked. */
  readonly midi = signal('');
  /** The names of the MIDI inputs of the browser that are heard. */
  readonly inputs = signal<string[]>([]);

  /** The keys at the foot of the page: as chosen, else where there is room and nothing else plays. */
  private readonly wanted = signal(localStorage.getItem('keys'));
  readonly keys = computed(() => {
    if (this.wanted()) return this.wanted() === 'shown';
    const room = innerHeight > 620 && (innerWidth >= 640 || this.nav.page().id === 'play');
    return room && this.instrument.link() === 'page' && this.nav.page().id !== 'console';
  });

  constructor() {
    effect(() => {
      const wanted = this.wanted();
      if (wanted) localStorage.setItem('keys', wanted);
    });
  }

  showKeys(on: boolean): void {
    this.wanted.set(on ? 'shown' : 'hidden');
  }

  private send(data: number[]): void {
    this.instrument.resume();
    this.instrument.send({ type: 'midi', data });
  }

  /** The backend's simulated player blows, tongues and slurs. */
  press(note: number, loudness = this.loudness()): void {
    if (this.held.includes(note)) return;
    this.held.push(note);
    this.instrument.resume();
    this.instrument.send({ type: 'key.press', note, loudness });
  }

  /** Louder or softer while a key is down. */
  shape(loudness: number): void {
    if (this.held.length) this.instrument.send({ type: 'key.shape', loudness });
  }

  release(note: number): void {
    const at = this.held.indexOf(note);
    if (at < 0) return;
    this.held.splice(at, 1);
    this.instrument.send({ type: 'key.release', note });
  }

  releaseAll(): void {
    [...this.held].forEach((note) => this.release(note));
  }

  /** A page put away may be stopped before the key comes up, and the note would hang. */
  hide(): void {
    if (document.hidden) this.silence();
  }

  silence(): void {
    this.releaseAll();
    if (!this.heldByMidi.size) return;
    for (const [channel, note] of this.heldByMidi.values()) {
      this.send([0x80 | channel, note, 0]);
      this.send([0xb0 | channel, 2, 0]);
    }
    this.heldByMidi.clear();
  }

  private pass(data: number[]): void {
    const [status, note, velocity] = data;
    const [kind, channel] = [status & 0xf0, status & 0x0f];
    if (kind === 0x90 && velocity > 0) this.heldByMidi.set(`${channel} ${note}`, [channel, note]);
    else if (kind === 0x80 || kind === 0x90) this.heldByMidi.delete(`${channel} ${note}`);
    this.send(data);
  }

  async useMidi(): Promise<void> {
    if (!navigator.requestMIDIAccess) {
      this.midi.set('This browser has no MIDI access. Chrome and Edge have it.');
      return;
    }
    try {
      const access = await navigator.requestMIDIAccess();
      const listen = () => {
        const inputs = [...access.inputs.values()];
        for (const input of inputs) {
          input.onmidimessage = ({ data }) => {
            // Channel messages only; clock and system messages stay here.
            if (data && data[0] < 0xf0) this.pass([...data]);
          };
        }
        this.inputs.set(inputs.map((i) => i.name ?? 'MIDI input'));
        this.midi.set(inputs.length ? '' : 'No MIDI input is connected to this device.');
      };
      access.onstatechange = listen;
      listen();
    } catch {
      this.midi.set('MIDI access was refused.');
    }
  }
}
