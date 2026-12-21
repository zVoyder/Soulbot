export type HostState = 'disabled' | 'idle' | 'warming' | 'listening' | 'transcribing' | 'thinking' | 'speaking' | 'error';
type LiveStage = 'listening' | 'transcribing' | 'thinking' | 'speaking';
type Route = 'desktop' | 'discord';

export class HostStatus {
  #state: HostState = 'disabled';
  #revision = 0;
  #active: {route:Route; controller:AbortController} | undefined;
  #discordArmed = false;
  get state() { return this.#state; }
  get route() { return this.#active?.route; }
  get discordArmed() { return this.#discordArmed; }
  setEnabled(enabled: boolean) {
    if (enabled === this.#discordArmed) return;
    this.#discordArmed = enabled;
    if (this.#active?.route === 'desktop') return;
    this.left();
  }
  // The actual Discord connection must already be Ready in an allowed channel.
  joined(approved: boolean) {
    if (!approved || !this.#discordArmed || this.#state !== 'idle') return;
    return this.#start('discord');
  }
  // An explicit click and an available microphone are enough; there is no Discord dependency.
  startDesktop(microphoneGranted: boolean) {
    if (!microphoneGranted || this.#active) return;
    return this.#start('desktop');
  }
  report(revision: number, status: LiveStage | 'error') {
    if (!this.#active || revision !== this.#revision || this.#active.controller.signal.aborted) return false;
    this.#state = status;
    if (status === 'error') this.#unload();
    return true;
  }
  left() {
    this.#unload();
    this.#state = this.#discordArmed ? 'idle' : 'disabled';
  }
  #start(route: Route) {
    const controller = new AbortController();
    this.#active = {route, controller};
    this.#state = 'warming';
    return {revision: this.#revision, signal: controller.signal};
  }
  #unload() {
    this.#revision++;
    this.#active?.controller.abort();
    this.#active = undefined;
  }
}
