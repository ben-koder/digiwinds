import { Service, inject } from '@angular/core';
import { Instrument } from './instrument.service';
import { Settings } from './protocol';
import { Analysis, Request, Studio } from './studio.service';
import { Sweep } from './sweep.service';

const help = `window.digiwinds: design a sound from a script. Every call returns a promise.
sounds()                      what can be opened
open(id?)                     start a draft from a sound (default: the selected one)
design()                      the draft: name, parameters with ranges, document
set({key: value, …})          change the draft; all or nothing
hear('draft' | 'original')    which one plays live
revert()  name(text)  load(document)  close()
reference(urlOrArrayBuffer)   the recording to compare with; returns its notes
measure({values?, breath?, take?, sound?})
                              render and analyse without changing the draft. Plays the take,
                              else the recording's notes at \`breath\`, else a test phrase.
                              \`measures\` compares with the recording; lower is closer.
sweep({key: [values], …}, {breath?, take?})
                              measure every combination beside the draft, shown under Compare
                              variants; returns [{index, set, measures, problems, unbeaten}]
controller()  setController({key: value, …})  monitor()
                              how the player's controller is read, and what it sends
takes()  record(on)  play(name?)  stop()  take(name)
                              recorded playing; play() uses the sound selected now, take()
                              gives the text that measure({take}) plays
midi(status, data1, data2)    a message as if the controller had sent it
effects()  setEffects({key: value, …})
presets()                     settings that come back at one press; "*" is a setting left alone
usePreset(id)  capturePreset(name?, settings?)  removePreset(id)
                              capturePreset keeps what is set now, by default sound, effects and
                              glide; it returns the id
stability({values?, sound?})  does it stay on its notes? held, swelling, slurred, repeated; lists what fails
card({values?, sound?})       all that is measured about how it plays, against the recording too if
                              there is one; a value above its limit is a fault`;

/** The designer's operations as plain data, for an AI that drives the browser. */
@Service()
export class DesignerApi {
  private readonly instrument = inject(Instrument);
  private readonly studio = inject(Studio);
  private readonly sweeps = inject(Sweep);

  publish(): void {
    const command = (type: string, more: Record<string, unknown> = {}) =>
      this.instrument.request({ type, ...more });
    const measure = async (request: Request = {}): Promise<Omit<Analysis, 'spectrogram'>> => {
      const draft = this.instrument.design()?.document;
      if (!request.sound && !draft) throw new Error('open() a sound first, or name one');
      const document = request.sound ? undefined : draft;
      const { analysis } = await this.studio.measure({ ...request, document });
      const { spectrogram: _, ...rest } = analysis;
      return rest;
    };
    Object.assign(window, {
      digiwinds: {
        help,
        sounds: async () => this.instrument.library(),
        design: async () => this.instrument.design(),
        open: (id?: string) => command('design.open', { id }),
        set: (values: Record<string, number>) => command('design.set', { values }),
        hear: (side: string) => command('design.hear', { side }),
        revert: () => command('design.revert'),
        name: (name: string) => command('design.name', { name }),
        load: (document: object) => command('design.load', { document }),
        close: () => command('design.close'),
        controller: async () => this.instrument.controller(),
        setController: (values: Settings) => command('controller.set', { values }),
        takes: async () => this.instrument.takes(),
        record: (on: boolean) => command('record', { on }),
        play: (name?: string) => command('take.play', { name }),
        stop: () => command('take.stop'),
        take: (name: string) => command('take.get', { name }),
        monitor: async () => this.instrument.monitor(),
        midi: (...data: number[]) => command('midi', { data }),
        effects: async () => this.instrument.effects(),
        setEffects: (values: Settings) => command('effects.set', { values }),
        presets: async () => this.instrument.presets()?.presets,
        usePreset: (id: string) => command('preset.use', { id }),
        capturePreset: (name?: string, keep?: string[]) => command('preset.capture', { name, keep }),
        removePreset: (id: string) => command('preset.remove', { id }),
        reference: async (source: string | ArrayBuffer) => {
          const file =
            typeof source === 'string' ? await (await fetch(source)).arrayBuffer() : source;
          const name = typeof source === 'string' ? source : 'recording';
          const { spectrogram: _, ...rest } = await this.studio.load(file, name);
          return rest;
        },
        measure,
        card: async (request: Request = {}) => {
          const document = request.sound ? undefined : this.instrument.design()?.document;
          if (!request.sound && !document) throw new Error('open() a sound first, or name one');
          return (await this.studio.cards([{ ...request, document }]))[0];
        },
        stability: (request: Request = {}) => measure({ ...request, stability: true }),
        sweep: async (vary: Record<string, number[]>, request: Request = {}) => {
          const design = this.instrument.design();
          if (!design) throw new Error('open() a sound first');
          const trials = await this.sweeps.run(design, vary, request);
          return trials.map((t) => ({ ...t, unbeaten: this.sweeps.best().has(t.index) }));
        },
      },
    });
  }
}
