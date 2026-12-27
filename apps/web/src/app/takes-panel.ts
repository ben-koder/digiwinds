import { Component, inject, signal } from '@angular/core';
import { save } from './files';
import { Icon } from './icon';
import { Instrument } from './instrument.service';
import { TakeSummary } from './protocol';
import { Studio } from './studio.service';

/** Record playing, hear it again with any sound, and hand it to the designer or a file. */
@Component({
  selector: 'dw-takes',
  imports: [Icon],
  template: `
    @if (instrument.settings(); as settings) {
      <div class="row">
        <button class="record" [attr.aria-pressed]="settings.recording" (click)="record(!settings.recording)">
          <dw-icon [name]="settings.recording ? 'stop' : 'record'" />
          {{ settings.recording ? 'Stop recording' : 'Record' }}
        </button>
        <p class="hint">A take keeps what you play, not how it sounds: any sound can play it again.</p>
      </div>
      @if (error()) {
        <p class="error" role="alert">{{ error() }}</p>
      }
      @if (instrument.takes().length) {
        <ul class="panel list">
          @for (take of instrument.takes(); track take.name) {
            <li>
              @if (settings.playing === take.name) {
                <button class="icon primary" [attr.aria-label]="'Stop ' + take.name" (click)="send('take.stop')">
                  <dw-icon name="stop" />
                </button>
              } @else {
                <button class="icon" [attr.aria-label]="'Play ' + take.name" (click)="play(take)">
                  <dw-icon name="start" />
                </button>
              }
              <div class="name">
                <strong>{{ take.name }}</strong>
                <p class="hint">
                  {{ length(take.seconds) }} · {{ take.notes }} notes
                  @if (take.sound) {
                    · {{ take.sound }}
                  }
                  @if (!take.complete) {
                    · incomplete
                  }
                </p>
              </div>
              <button class="chip" [disabled]="busy()" (click)="render(take)">Save as audio</button>
              <button class="chip" [disabled]="busy()" (click)="text(take)">Save the take</button>
              <button
                class="chip"
                [disabled]="busy()"
                [attr.aria-pressed]="studio.take()?.name === take.name"
                title="The design page measures sounds with this take"
                (click)="use(take)"
              >
                Use for designing
              </button>
            </li>
          }
        </ul>
      } @else {
        <p class="empty hint">No takes yet. The red button at the top records from any page.</p>
      }
    }
  `,
  styles: `
    :host {
      display: grid;
      grid-template-columns: minmax(0, 1fr);
      gap: 1rem;
    }

    .record {
      color: var(--alert);

      &[aria-pressed='true'] {
        background: var(--alert);
        border-color: var(--alert);
        color: var(--page);
      }
    }

    .panel {
      gap: 0;
      padding-block: 0.3rem;
    }

    .name {
      flex: 1 1 14rem;
    }
  `,
})
export class TakesPanel {
  protected readonly instrument = inject(Instrument);
  protected readonly studio = inject(Studio);
  protected readonly error = signal('');
  protected readonly busy = signal(false);

  protected length(seconds: number): string {
    const minutes = Math.floor(seconds / 60);
    return minutes ? `${minutes} min ${Math.round(seconds % 60)} s` : `${seconds} s`;
  }

  protected send(type: string, more: Record<string, unknown> = {}): void {
    this.instrument.send({ type, ...more });
  }

  protected record(on: boolean): void {
    this.instrument.resume();
    this.send('record', { on });
  }

  protected play(take: TakeSummary): void {
    this.instrument.resume();
    this.send('take.play', { name: take.name });
  }

  private async fetched(take: TakeSummary, then: (text: string) => void | Promise<void>): Promise<void> {
    this.busy.set(true);
    this.error.set('');
    try {
      await then((await this.instrument.request({ type: 'take.get', name: take.name })) as string);
    } catch (error) {
      this.error.set(`${take.name}: ${(error as Error).message}`);
    } finally {
      this.busy.set(false);
    }
  }

  protected text(take: TakeSummary): Promise<void> {
    return this.fetched(take, (text) => save(`${take.name}.jsonl`, 'application/jsonl', text));
  }

  protected use(take: TakeSummary): Promise<void> {
    if (this.studio.take()?.name === take.name) {
      this.studio.take.set(undefined);
      return Promise.resolve();
    }
    return this.fetched(take, (text) => this.studio.take.set({ name: take.name, text }));
  }

  /** Rendered by the sound selected now, or the draft while it is heard; without the effects. */
  protected render(take: TakeSummary): Promise<void> {
    return this.fetched(take, async (text) => {
      const design = this.instrument.design();
      const sound =
        design?.heard === 'draft'
          ? { document: design.document }
          : { sound: this.instrument.sound()?.instrument };
      const { audio } = await this.studio.measure({ ...sound, take: text });
      save(`${take.name}.wav`, 'audio/wav', this.studio.wav(audio));
    });
  }
}
