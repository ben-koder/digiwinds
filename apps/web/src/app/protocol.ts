/** The message protocol of `digiwinds_app::protocol`. The state lives behind it. */
export interface PartSound {
  instrument: string;
  engine: string;
  model: string;
  name: string;
  /** Its name alone, without its id or engine. */
  title: string;
  about: About;
  program: number;
  revision: number;
  pending: boolean;
}

/** Where a sound comes from and what others may do with it, as far as it says. */
export interface About {
  origin?: string;
  credits?: string;
  license?: string;
}

export interface PartSettings {
  volume: number;
  /** Volume of the band in a piece, beside the lead. */
  band: number;
  breathFloor: number;
  octave: boolean;
  switchAtRest: boolean;
  autoAudition: boolean;
  recording: boolean;
  /** The name of the take that is playing. */
  playing: string | null;
  tuning: Tuning;
}

export interface Tuning {
  /** Hz. */
  a4: number;
  temperament: string;
  /** Pitch class the temperament is laid out from, 0 = C. */
  root: number;
}

/** A piece that shows what the instruments can do. */
export interface Demo {
  id: string;
  kind: string;
  title: string;
  composer: string;
  about: string;
  rights: string;
  /** Sounds that suit the lead, the first to begin with. */
  suggested: string[];
  /** Who plays along. */
  band: string[];
}

/** The piece that is playing. */
export interface Performance {
  id: string;
  at: number;
  seconds: number;
  /** The listener has taken the tune. */
  yours: boolean;
}

export interface TakeSummary {
  name: string;
  seconds: number;
  notes: number;
  sound: string | null;
  /** Nothing is missing in it. */
  complete: boolean;
}

export type Settings = Record<string, string | number | boolean>;

/** How the controller is read: the settings and what they make of its values. */
export interface Controller {
  settings: Settings;
  note: string;
  /** Percent for each raw breath value, 0 to 127. */
  breathCurve: number[];
  /** Percent for deflections from -100 % to 100 % in steps of 2 %. */
  bendCurve: number[];
  /** What a running calibration asks of the player. */
  calibration: 'rest' | 'play' | null;
}

export type Choices = Record<string, { id: string; name: string }[]>;

/** One kind of message the controller sends. */
export interface MonitorRow {
  input: string;
  channel: number;
  raw: number;
  low: number;
  high: number;
  count: number;
  mapped: string;
  used: boolean;
  /** What it drives, or why it is ignored. */
  route: string;
}

/** What a preset can hold, in the order it is shown. */
export const presetSettings = [
  { id: 'sound', name: 'Sound' },
  { id: 'effects', name: 'Effects' },
  { id: 'glide', name: 'Glide' },
  { id: 'bend', name: 'Pitch bend' },
  { id: 'tuning', name: 'Tuning' },
  { id: 'volume', name: 'Volume' },
  { id: 'octave', name: 'Octave below' },
] as const;

export type SettingId = (typeof presetSettings)[number]['id'];

/** Settings in words; null where a preset leaves one as it is. */
export type Texts = Record<SettingId | 'engine', string | null>;

/** A MIDI message that acts as a button. */
export interface Trigger {
  type: 'cc' | 'program';
  number: number;
}

/** Settings that come back together at one press. */
export interface Preset {
  id: string;
  name: string;
  /** The digit on the computer's keyboard. */
  key: number | null;
  midi: Trigger | null;
  midiText: string | null;
  /** `*` for a setting that stays as it is. */
  settings: Record<SettingId, unknown>;
  texts: Texts;
}

export interface Presets {
  version: number;
  presets: Preset[];
  next: Trigger | null;
  previous: Trigger | null;
  nextText: string | null;
  previousText: string | null;
  /** The name of the one just removed, while it can come back. */
  removed: string | null;
  /** What waits for a MIDI message: a preset's id, `next` or `previous`. */
  learning: string | null;
}

/** The preset a part used last, and what the part has now. */
export interface PresetInUse {
  id: string | null;
  /** Something the preset holds is different now. */
  changed: boolean;
  now: Texts;
}

export interface EffectPreset {
  name: string;
  values: Settings;
}

export interface Meters {
  sampleRate?: number;
  /** These only `dw-sound` tells. */
  device?: string;
  midiPort?: string;
  callbackFrames?: number;
  peakLoadPercent?: number;
  /** Dropouts with the buffer in use. */
  xruns?: number;
}

/** The devices of a `dw-sound`. */
export interface Devices {
  settings: { host: string; output: string; buffer: number; rate: number; midi: string };
  changing: boolean;
  /** What works only in part, or why the last change was not made. */
  note: string | null;
  problem: string | null;
}

/** What the controller sends right now. */
export interface Input {
  /** 0–127, as sent. */
  breath: number;
  /** The last key pressed, while it is held. */
  note: number | null;
}

export interface LibraryEntry {
  id: string;
  name: string;
  title: string;
  engine: string;
  /** A slot of a bank. */
  program: boolean;
  /** Sounds of one engine with the same family are versions of one instrument. */
  family: string;
  /** Another version of the instrument that stands before it. */
  version: boolean;
}

export type Command = { type: string } & Record<string, unknown>;

export type Message =
  | { type: 'state'; signals: Record<string, unknown>; notice?: string }
  | { type: 'ack'; requestId?: number; value?: unknown }
  | { type: 'error'; message: string; requestId?: number };

/** Where the sessions live. */
export interface Backend {
  /** Resolves once the backend is there; `lost` is called if it goes away. */
  connect(message: (m: Message) => void, lost: (why: string) => void): Promise<void>;
  send(command: Command): void;
  /** Called from a user gesture: browsers start sound only then. */
  resume(): void;
  close(): void;
}

export interface Parameter {
  key: string;
  group: string;
  unit: string;
  min: number;
  max: number;
  log: boolean;
  integer: boolean;
  appliesWith: string | null;
  /** Names of the values 0, 1, 2 … if it is a choice. */
  choices: string[];
  value: number;
  /** The value in the sound the draft started from. */
  original: number;
}

export interface Design {
  original: { id: string; name: string };
  heard: 'draft' | 'original' | 'other';
  name: string;
  changed: number;
  parameters: Parameter[];
  about: About;
  /** The draft as it is saved. */
  document: object;
}

/** A control change of one input. */
export interface Control {
  source: string;
  cc: number;
}

/** Which inputs play which part, as it is saved. */
export interface Routing {
  version: number;
  /** Absent means on. */
  enabled?: boolean;
  sources: { id: string; port: string }[];
  parts: PartRoute[];
}

export interface PartRoute {
  player: string;
  /** The input that blows, if not the player. */
  breath?: string;
  /** Both parts are meant to be played by the same input. */
  layer?: boolean;
  /** What the footswitch steps through; the part starts on the first. */
  sounds?: string[];
  bend?: (Control & { semitones: number })[];
  gain?: Control;
  nextSound?: Control;
}

/** The routing of a `dw-sound`; the instrument in the page has none. */
export interface RoutingState {
  revision: number;
  /** The name of the file it is saved in. */
  file: string | null;
  routing: Routing | null;
  /** The inputs of the routing in use: the port each is on, or why it has none. */
  inputs: { id: string; port: string | null; problem: string | null }[];
  /** The machine's MIDI inputs, and what to call each in a routing. */
  ports: { name: string; match: string }[];
}

/** The last control change of an input, and how many it sent. */
export interface Activity extends Record<'cc' | 'value' | 'count', number> {
  id: string;
}
