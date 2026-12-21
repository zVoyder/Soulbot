export type HostState = 'disabled' | 'idle' | 'warming' | 'listening' | 'transcribing' | 'thinking' | 'speaking' | 'error';
type LiveStage = 'listening' | 'transcribing' | 'thinking' | 'speaking';

export class HostStatus {
  #state: HostState = 'disabled';
  #revision = 0;
  #active: AbortController | undefined;
  get state() { return this.#state; }
  setEnabled(enabled: boolean) {
    if (enabled === (this.#state !== 'disabled')) return;
    this.#unload();
    this.#state = enabled ? 'idle' : 'disabled';
  }
  // Pass true only after the actual Discord connection reaches Ready in an allowed channel.
  joined(approved: boolean) {
    if (!approved || this.#state !== 'idle') return;
    const controller = new AbortController();
    this.#active = controller;
    this.#state = 'warming';
    return {revision: this.#revision, signal: controller.signal};
  }
  report(revision: number, status: LiveStage | 'error') {
    if (!this.#active || revision !== this.#revision || this.#active.signal.aborted) return false;
    this.#state = status;
    if (status === 'error') this.#unload();
    return true;
  }
  left() {
    this.#unload();
    if (this.#state !== 'disabled') this.#state = 'idle';
  }
  #unload() {
    this.#revision++;
    this.#active?.abort();
    this.#active = undefined;
  }
}
