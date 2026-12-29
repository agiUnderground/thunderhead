/**
 * Tiny bridge between Settings → Voice (which lives in the settings sidebar)
 * and the chat field (which owns the voice pipeline and task creation). The
 * "Test with audio file" control plays a file through the exact same capture →
 * Whisper → chat-field → task path as the microphone.
 */

export interface VoiceTestState {
  running: boolean;
  name: string | null;
  /** Seconds of the file played so far. */
  elapsedSec: number;
  /** Length of the file in seconds. */
  durationSec: number;
  /** Latest interim transcript of the running test. */
  interim: string;
  /** Last finished sentence of the test (it was sent as a task). */
  committed: string;
}

type StartHandler = (file: File) => void;
type StopHandler = () => void;

let startHandler: StartHandler | null = null;
let stopHandler: StopHandler | null = null;
const EMPTY: VoiceTestState = {
  running: false,
  name: null,
  elapsedSec: 0,
  durationSec: 0,
  interim: '',
  committed: '',
};
let state: VoiceTestState = { ...EMPTY };
const listeners = new Set<(s: VoiceTestState) => void>();

/** Registered by the chat field while it is mounted. */
export function setVoiceTestHandlers(handlers: { start: StartHandler; stop: StopHandler } | null): void {
  startHandler = handlers?.start ?? null;
  stopHandler = handlers?.stop ?? null;
  if (!handlers) setVoiceTestState({ ...EMPTY });
}

export function setVoiceTestState(next: Partial<VoiceTestState>): void {
  state = { ...state, ...next };
  listeners.forEach((l) => l(state));
}

/** Patch a few fields without losing the rest (e.g. running while transcripts arrive). */
export function updateVoiceTestState(patch: Partial<VoiceTestState>): void {
  setVoiceTestState(patch);
}

export function getVoiceTestState(): VoiceTestState {
  return state;
}

export function subscribeVoiceTestState(listener: (s: VoiceTestState) => void): () => void {
  listeners.add(listener);
  listener(state);
  return () => {
    listeners.delete(listener);
  };
}

/** True when the chat field is mounted and accepted the file. */
export function startVoiceTest(file: File): boolean {
  if (!startHandler) return false;
  startHandler(file);
  return true;
}

export function stopVoiceTest(): void {
  stopHandler?.();
}
