export type Address = 'direct' | 'follow-up' | 'ambient';
export type Transcript = {speakerId: string; text: string; address: Address};
export type Persona = {id: string; name: string; avatar?: string; soul: string; modelId: string; voiceId: string};
type Turn = {personaId: string; request: Transcript; signal: AbortSignal; epoch: number};
type AudioControl = {pause():void; resume():void; stop():void};

export class Conversation {
  #persona: Persona;
  #session = 0;
  #epoch = 0;
  #latest: {controller: AbortController; turn: Turn} | undefined;
  #activeSpeakers = new Map<string, number>();
  #startedSequence = 0;
  #acceptedSequence = 0;
  #audio: AudioControl;

  constructor(persona: Persona, audio: AudioControl) { this.#persona = {...persona}; this.#audio = audio; }
  // An adapter captures this before transcribing and passes it back on completion.
  get session() { return this.#session; }
  switchPersona(persona: Persona) { this.reset(); this.#persona = {...persona}; }
  reset() {
    this.#session++;
    this.#discard();
    this.#activeSpeakers.clear();
  }
  speechStart(session: number, authenticatedSpeakerId: string) {
    if (session !== this.#session || !authenticatedSpeakerId) return;
    if (this.#activeSpeakers.has(authenticatedSpeakerId)) return;
    this.#activeSpeakers.set(authenticatedSpeakerId, ++this.#startedSequence);
    if (this.#latest) this.#audio.pause();
  }
  speechEnd(session: number, speakerId: string, transcript?: Omit<Transcript, 'speakerId'>) {
    if (session !== this.#session) return;
    const sequence = this.#activeSpeakers.get(speakerId);
    if (sequence === undefined) return;
    this.#activeSpeakers.delete(speakerId);
    if (sequence > this.#acceptedSequence && transcript && transcript.address !== 'ambient' && transcript.text.trim()) {
      this.#acceptedSequence = sequence;
      this.#discard();
      const controller = new AbortController();
      const turn: Turn = {personaId: this.#persona.id, request: {...transcript, speakerId}, signal: controller.signal, epoch: this.#epoch};
      this.#latest = {controller, turn};
      return turn;
    }
    if (!this.#activeSpeakers.size && this.#latest) this.#audio.resume();
  }
  isCurrent(turn: Turn) { return this.#latest?.turn === turn && !turn.signal.aborted; }
  canPlay(turn: Turn) { return this.isCurrent(turn) && this.#activeSpeakers.size === 0; }
  #discard() { this.#epoch++; this.#latest?.controller.abort(); this.#latest = undefined; this.#audio.stop(); }
}

// Deliberately deterministic first-pass policy. Invalid input fails quiet.
// Continuation is same-speaker and expires; ambient participation needs a separate opt-in policy.
export function classifyAddress(text: string, aliases: string[], speakerId: string, previous?: {speakerId: string; elapsedMs: number}): Address {
  const clean = (s: string) => s.normalize('NFKC').toLocaleLowerCase().trim();
  const t = clean(text);
  if (!t) return 'ambient';
  const first = t.replace(/^(?:ehi|ciao|hey)[\s,]+/u,'');
  for(const a of aliases.map(clean).filter(Boolean)){
    if (first === a || (first.startsWith(a) && /^[\s,:!?]/u.test(first.slice(a.length)))) return 'direct';
  }
  const elapsed = previous?.elapsedMs ?? Infinity;
  if (previous?.speakerId === speakerId && elapsed>=0 && elapsed<=12_000 && /^(?:e\s|ma\s|quindi\s|puoi\s|cosa\s|come\s)/u.test(t)) return 'follow-up';
  return 'ambient';
}
