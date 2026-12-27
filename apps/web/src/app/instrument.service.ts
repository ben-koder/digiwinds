import { Service, Signal, WritableSignal, computed, signal } from '@angular/core';
import { LocalBackend } from './backend/local';
import { RemoteBackend } from './backend/remote';
import {
  Activity,
  Backend,
  Choices,
  Command,
  Controller,
  Demo,
  Design,
  Devices,
  EffectPreset,
  Input,
  LibraryEntry,
  Message,
  Meters,
  MonitorRow,
  PartSettings,
  PartSound,
  Performance,
  PresetInUse,
  Presets,
  RoutingState,
  Settings,
  TakeSummary,
} from './protocol';

/** The engines by name, the first-class one first. */
export const engines: Record<string, string> = {
  synth: 'Synth',
  spectral: 'Spectral',
  waveguide: 'Waveguide',
  hybrid: 'Hybrid',
  ewi: 'EWI 4000s',
};

/** How often a lost connection is tried again. */
const AGAIN_MS = 2000;

export type Link = 'connecting' | 'page' | 'remote' | 'lost';

/**
 * The backend's state as Angular signals. Nothing here is the truth: each signal holds what the
 * backend last published, and every change is a command sent to it.
 */
@Service()
export class Instrument {
  private backend?: Backend;
  private readonly store = new Map<string, WritableSignal<unknown>>();
  private readonly waiting = new Map<number, (error?: Error, value?: unknown) => void>();
  private requests = 0;
  /** The `dw-sound` that serves this page has let it in. */
  private accepted = false;

  /** Where a `dw-sound` is expected: the one serving this page, if one does. */
  readonly home = signal('ws://127.0.0.1:7878');
  readonly link = signal<Link>('connecting');
  /** The last thing to tell the user, and whether it is something that failed. */
  readonly message = signal('');
  readonly failed = signal(false);
  /** Those that keep their own copy of the state, like the terminal. */
  private readonly followers = new Set<(message: Message) => void>();
  readonly part = signal(1);
  /** Changes the backend refused. */
  readonly refusals = signal(0);

  readonly library = this.named<LibraryEntry[]>('library', []);
  /** The library by engine. */
  readonly groups = computed(() => {
    const groups = new Map<string, LibraryEntry[]>();
    for (const entry of this.library()) {
      const name = engines[entry.engine] ?? entry.engine;
      groups.set(name, [...(groups.get(name) ?? []), entry]);
    }
    const rank = (name: string) => Object.values(engines).indexOf(name);
    return [...groups]
      .map(([name, sounds]) => ({ name, sounds }))
      .sort((a, b) => rank(a.name) - rank(b.name));
  });

  readonly meters = this.named<Meters>('meters', {});
  private readonly second = this.named<PartSound | undefined>('part2.sound', undefined);
  readonly parts = computed(() => (this.second() ? [1, 2] : [1]));
  readonly sound = computed(() => this.value(`part${this.part()}.sound`)() as PartSound | undefined);
  readonly settings = computed(
    () => this.value(`part${this.part()}.settings`)() as PartSettings | undefined,
  );

  /** The library by instrument: one of each family, whatever engine makes it. */
  readonly families = computed(() => {
    const families = new Map<string, LibraryEntry[]>();
    for (const entry of this.library()) {
      const id = entry.program ? entry.id : entry.family;
      families.set(id, [...(families.get(id) ?? []), entry]);
    }
    const rank = (entry: LibraryEntry) => Object.keys(engines).indexOf(entry.engine);
    return [...families]
      .map(([id, all]) => {
        const sounds = [...all].sort((a, b) => rank(a) - rank(b));
        return { id, title: (sounds.find((e) => !e.version) ?? sounds[0]).title, sounds };
      })
      .sort((a, b) => rank(a.sounds[0]) - rank(b.sounds[0]));
  });

  readonly presets = this.named<Presets | undefined>('presets', undefined);
  readonly preset = computed(
    () => this.value(`part${this.part()}.preset`)() as PresetInUse | undefined,
  );

  readonly controllerChoices = this.named<Choices>('controllerChoices', {});
  readonly takes = this.named<TakeSummary[]>('takes', []);
  readonly demos = this.named<Demo[]>('demos', []);
  readonly performance = computed(
    () =>
      (this.value(`part${this.part()}.performance`)() as Performance | null | undefined) ??
      undefined,
  );
  readonly temperaments = this.named<{ id: string; name: string }[]>('temperaments', []);
  readonly effectPresets = this.named<EffectPreset[]>('effectPresets', []);
  readonly effects = computed(
    () => this.value(`part${this.part()}.effects`)() as Settings | undefined,
  );
  readonly controller = computed(
    () => this.value(`part${this.part()}.controller`)() as Controller | undefined,
  );
  readonly monitor = computed(
    () => (this.value(`part${this.part()}.monitor`)() as MonitorRow[] | undefined) ?? [],
  );

  readonly input = computed(
    () => this.value(`part${this.part()}.input`)() as Input | undefined,
  );

  readonly devices = this.named<Devices | undefined>('devices', undefined);
  readonly routing = this.named<RoutingState | undefined>('routing', undefined);
  readonly activity = this.named<Activity[]>('routing.activity', []);

  readonly design = computed(
    () => (this.value(`part${this.part()}.design`)() as Design | null | undefined) ?? undefined,
  );

  /** Tells everything there is to know, then every change as it comes; returns how to stop it. */
  follow(told: (message: Message) => void): () => void {
    const signals = Object.fromEntries([...this.store].map(([name, held]) => [name, held()]));
    told({ type: 'state', signals });
    this.followers.add(told);
    return () => this.followers.delete(told);
  }

  /** Tells the user something in passing. */
  tell(text: string, failed = false): void {
    this.message.set(text);
    this.failed.set(failed);
  }

  private value(name: string): WritableSignal<unknown> {
    let held = this.store.get(name);
    if (!held) {
      held = signal<unknown>(undefined);
      this.store.set(name, held);
    }
    return held;
  }

  private named<T>(name: string, empty: T): Signal<T> {
    const held = this.value(name);
    return computed(() => (held() as T | undefined) ?? empty);
  }

  /** Served by `dw-sound`, the page controls it; else it plays by itself. */
  async start(): Promise<void> {
    const served = await fetch('dw-sound.json')
      .then(async (response) => (response.ok ? (await response.json()).control === true : false))
      .catch(() => false);
    if (!served) return this.connect();
    this.home.set(`ws://${location.host}`);
    // Such a link opened in this tab changes only the fragment: start again to take it.
    addEventListener('hashchange', () => location.hash.startsWith('#token=') && location.reload());
    // The link `dw-sound --web-link` prints carries the token. It leaves the address bar at once.
    const given = new URLSearchParams(location.hash.slice(1)).get('token');
    if (given !== null) history.replaceState(null, '', location.pathname);
    // A phone that slept has lost the connection, and so has everyone when dw-sound was restarted.
    const back = () => {
      // Empty where dw-sound trusts the network the page came from.
      const token = localStorage.getItem('token') ?? '';
      if (!document.hidden && this.link() === 'lost' && this.accepted) void this.control(this.home(), token);
    };
    document.addEventListener('visibilitychange', back);
    setInterval(back, AGAIN_MS);
    this.volumeKeys();
    await this.control(this.home(), given ?? localStorage.getItem('token') ?? '');
  }

  /** Connects to a `dw-sound`; a token it accepts is remembered for the one serving the page. */
  async control(url: string, token: string): Promise<void> {
    await this.connect(new RemoteBackend(url, token));
    if (this.link() === 'lost' && !token && this.message() === 'wrong token') {
      this.tell('This dw-sound asks for its token. Open the link or the code that carries it.');
    }
    if (this.link() !== 'remote') return;
    this.accepted = url === this.home();
    if (this.accepted && token) localStorage.setItem('token', token);
  }

  /** The keys on the side of a handheld that shows this page and nothing else. Elsewhere they never get here. */
  private volumeKeys(): void {
    addEventListener('keydown', (event) => {
      const step = { AudioVolumeUp: 5, AudioVolumeDown: -5 }[event.key];
      const volume = this.settings()?.volume;
      if (!step || volume === undefined) return;
      event.preventDefault();
      this.send({ type: 'volume', value: Math.min(Math.max(volume + step, 0), 100) });
    });
  }

  async connect(backend: Backend = new LocalBackend()): Promise<void> {
    this.backend?.close();
    this.abandon('The connection changed.');
    this.backend = backend;
    this.link.set('connecting');
    this.message.set('');
    this.part.set(1);
    this.store.forEach((held) => held.set(undefined));
    try {
      await backend.connect(
        (m) => this.receive(backend, m),
        (why) => {
          if (this.backend !== backend) return;
          this.abandon(why);
          this.link.set('lost');
          this.tell(why, true);
        },
      );
      if (this.backend === backend) {
        this.link.set(backend instanceof LocalBackend ? 'page' : 'remote');
      }
    } catch (error) {
      if (this.backend !== backend) return;
      backend.close();
      this.backend = undefined;
      this.link.set('lost');
      this.tell(error instanceof Error ? error.message : String(error), true);
    }
  }

  private abandon(why: string): void {
    this.waiting.forEach((done) => done(new Error(why)));
    this.waiting.clear();
  }

  private receive(from: Backend, message: Message): void {
    if (this.backend !== from) return;
    if (message.type !== 'state' && message.requestId !== undefined) {
      const done = this.waiting.get(message.requestId);
      this.waiting.delete(message.requestId);
      if (message.type === 'error') done?.(new Error(message.message));
      else done?.(undefined, message.value);
    }
    if (message.type === 'error') {
      this.tell(message.message, true);
      this.refusals.update((n) => n + 1);
    }
    if (message.type !== 'state') return;
    for (const [name, value] of Object.entries(message.signals)) this.value(name).set(value);
    // The part shown may be the one that was taken away.
    if (!this.parts().includes(this.part())) this.part.set(1);
    if (message.notice) this.tell(message.notice);
    this.followers.forEach((told) => told(message));
  }

  /** A command for the chosen part. */
  send(command: Command): void {
    // What was refused before is old news; a note is not a new attempt.
    if (!/^(midi|key\.)/.test(command.type) && this.link() !== 'lost') this.message.set('');
    this.backend?.send({ part: this.part(), ...command });
  }

  /** A command whose outcome is awaited: resolved once the signals show what it did. */
  request(command: Command): Promise<unknown> {
    const link = this.link();
    if (link !== 'page' && link !== 'remote') return Promise.reject(new Error('Not connected.'));
    const requestId = ++this.requests;
    return new Promise((resolve, reject) => {
      this.waiting.set(requestId, (error, value) => (error ? reject(error) : resolve(value)));
      this.send({ ...command, requestId });
    });
  }

  resume(): void {
    this.backend?.resume();
  }
}
