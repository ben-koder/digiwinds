import { Component, computed, inject, signal } from '@angular/core';
import { Icon } from './icon';
import { Instrument } from './instrument.service';
import { Parameter } from './protocol';

const STEPS = 1000;

/** Every parameter of the draft, from the backend's own tables, in folding groups. */
@Component({
  selector: 'dw-parameters',
  imports: [Icon],
  template: `
    <div class="row">
      <input
        class="grow"
        type="search"
        placeholder="Find a parameter"
        aria-label="Find a parameter"
        (input)="query.set($any($event.target).value.toLowerCase())"
      />
      <label class="check">
        <input
          type="checkbox"
          (change)="changedOnly.set($any($event.target).checked)"
        />
        Changed only
      </label>
    </div>
    @for (group of groups(); track group.name) {
      <details
        [open]="isOpen(group.name)"
        (toggle)="toggled(group.name, $any($event.target).open)"
      >
        <summary>
          {{ group.name }}
          @if (group.changed) {
            <b class="badge">{{ group.changed }} changed</b>
          }
        </summary>
        @if (isOpen(group.name)) {
          @for (p of group.parameters; track p.key) {
            <div class="parameter" [class.changed]="p.value !== p.original">
              <span [title]="p.key">{{ label(p) }}</span>
              @if (p.choices.length) {
                <select
                  class="choice"
                  [attr.aria-label]="p.key"
                  (change)="set(p.key, +$any($event.target).value)"
                >
                  @for (choice of p.choices; track choice; let i = $index) {
                    <option [value]="i" [selected]="i === p.value">
                      {{ choice }}
                    </option>
                  }
                </select>
              } @else {
                <input
                  type="range"
                  [attr.aria-label]="p.key"
                  min="0"
                  [max]="logarithmic(p) ? steps : p.max - p.min"
                  [step]="logarithmic(p) || p.integer ? 1 : 'any'"
                  [value]="position(p)"
                  [style.--at]="(100 * position(p)) / (logarithmic(p) ? steps : p.max - p.min) + '%'"
                  (input)="slide(p, +$any($event.target).value)"
                />
                <input
                  type="number"
                  [attr.aria-label]="p.key + ' value'"
                  [min]="p.min"
                  [max]="p.max"
                  [step]="p.integer ? 1 : 'any'"
                  [value]="round(p.value)"
                  (change)="set(p.key, +$any($event.target).value)"
                />
              }
              <span class="unit">{{ p.unit }}</span>
              <button
                class="icon plain"
                [disabled]="p.value === p.original"
                [title]="'Back to ' + round(p.original)"
                [attr.aria-label]="'Back to ' + round(p.original)"
                (click)="set(p.key, p.original)"
              >
                <dw-icon name="undo" />
              </button>
            </div>
          }
        }
      </details>
    }
  `,
  styles: `
    :host {
      container-type: inline-size;
    }

    .row .grow {
      flex: 0 1 20rem;
    }

    details {
      border-top: 1px solid var(--line);
      padding-top: 0.3rem;
    }

    .badge {
      margin-inline-start: 0.4rem;
      border-color: var(--accent);
      color: var(--accent);
      font-weight: 400;
    }

    .parameter {
      display: grid;
      grid-template-columns: 13rem minmax(6rem, 1fr) 6rem 4rem var(--control);
      align-items: center;
      gap: 0.6rem;
      font-size: var(--small);
      padding-block: 0.1rem;

      & button:disabled {
        visibility: hidden;
      }
    }

    .choice {
      grid-column: span 2;
    }

    .changed > span:first-child {
      color: var(--accent);
      font-weight: 600;
    }

    .unit {
      color: var(--quiet);
    }

    @container (width < 38rem) {
      .parameter {
        grid-template-columns: minmax(0, 1fr) 6rem var(--control);

        & input[type='range'] {
          grid-column: 1 / -1;
          grid-row: 2;
        }

        & .choice {
          grid-column: 2;
        }

        & .unit {
          display: none;
        }
      }
    }
  `,
})
export class Parameters {
  private readonly instrument = inject(Instrument);
  private readonly pending = new Map<string, number>();

  protected readonly steps = STEPS;
  protected readonly query = signal('');
  protected readonly changedOnly = signal(false);
  private readonly open = signal<ReadonlySet<string>>(new Set());

  protected readonly groups = computed(() => {
    const groups = new Map<
      string,
      { name: string; parameters: Parameter[]; changed: number }
    >();
    for (const p of this.instrument.design()?.parameters ?? []) {
      if (this.changedOnly() && p.value === p.original) continue;
      if (!p.key.toLowerCase().includes(this.query())) continue;
      const group = groups.get(p.group) ?? {
        name: p.group,
        parameters: [],
        changed: 0,
      };
      group.parameters.push(p);
      group.changed += p.value === p.original ? 0 : 1;
      groups.set(p.group, group);
    }
    return [...groups.values()];
  });

  /** While searching, what is found is shown. */
  protected isOpen(name: string): boolean {
    return this.query() !== '' || this.changedOnly() || this.open().has(name);
  }

  protected toggled(name: string, open: boolean): void {
    if (this.query() !== '' || this.changedOnly()) return;
    const next = new Set(this.open());
    if (open) next.add(name);
    else next.delete(name);
    this.open.set(next);
  }

  protected label(p: Parameter): string {
    return p.key.slice(p.key.lastIndexOf('.') + 1).replaceAll('_', ' ');
  }

  protected round(value: number): number {
    return Math.round(value * 1000) / 1000;
  }

  protected logarithmic(p: Parameter): boolean {
    return p.log && p.min > 0;
  }

  protected position(p: Parameter): number {
    if (!this.logarithmic(p)) return p.value - p.min;
    return (Math.log(p.value / p.min) / Math.log(p.max / p.min)) * STEPS;
  }

  protected slide(p: Parameter, at: number): void {
    const value = this.logarithmic(p)
      ? p.min * (p.max / p.min) ** (at / STEPS)
      : p.min + at;
    this.set(
      p.key,
      Math.min(p.max, Math.max(p.min, p.integer ? Math.round(value) : value)),
    );
  }

  /** At most one command a frame, however fast a slider moves. */
  protected set(key: string, value: number): void {
    if (this.pending.size === 0) {
      requestAnimationFrame(() => {
        this.instrument.send({
          type: 'design.set',
          values: Object.fromEntries(this.pending),
        });
        this.pending.clear();
      });
    }
    this.pending.set(key, value);
  }
}
