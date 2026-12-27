import { Component, computed, inject } from '@angular/core';
import { Connection } from '../connection';
import { ControllerPanel } from '../controller-panel';
import { DevicesPanel } from '../devices-panel';
import { Instrument } from '../instrument.service';
import { Nav } from '../nav.service';
import { PreferencesPanel } from '../preferences-panel';
import { RoutingPanel } from '../routing-panel';
import { SignalPath } from '../signal-path';

/** To get it working: the way from the controller to the ear first, then each station in full. */
@Component({
  selector: 'dw-setup-page',
  imports: [Connection, ControllerPanel, DevicesPanel, PreferencesPanel, RoutingPanel, SignalPath],
  template: `
    <div class="tabs" role="navigation" aria-label="Setup">
      @for (tab of tabs(); track tab.id) {
        <a [href]="nav.link('setup', tab.id)" [attr.aria-current]="tab.id === shown() ? 'page' : null">{{ tab.name }}</a>
      }
    </div>
    @switch (shown()) {
      @case ('controller') {
        <dw-controller />
      }
      @case ('players') {
        <dw-routing />
      }
      @case ('connection') {
        <section class="panel"><dw-connection /></section>
      }
      @case ('preferences') {
        <dw-preferences />
      }
      @default {
        <dw-signal-path />
        <dw-devices />
      }
    }
  `,
  styles: `
    :host {
      display: grid;
      grid-template-columns: minmax(0, 1fr);
      gap: 1rem;
    }
  `,
})
export class SetupPage {
  protected readonly nav = inject(Nav);
  private readonly instrument = inject(Instrument);
  protected readonly tabs = computed(() => [
    { id: 'signal', name: 'Signal' },
    { id: 'controller', name: 'Controller' },
    // Only a dw-sound has a routing.
    ...(this.instrument.routing() ? [{ id: 'players', name: 'Players and pedals' }] : []),
    { id: 'connection', name: 'Connection' },
    { id: 'preferences', name: 'Preferences' },
  ]);
  protected readonly shown = computed(
    () => this.tabs().find((tab) => tab.id === this.nav.tab())?.id ?? 'signal',
  );
}
