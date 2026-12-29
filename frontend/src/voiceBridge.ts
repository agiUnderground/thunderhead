/**
 * Tiny bridge between Settings → Voice (which lives in the settings sidebar)
 * and the chat field (which owns the voice pipeline and task creation). The
 * "Test with audio file" control plays a file through the exact same capture →
 * Whisper → chat-field → task path as the microphone.
 */

export interface VoiceTestState {
  running: boolean;
  name: string | null;
}

type StartHandler = (file: File) => void;
type StopHandler = () => void;

let startHandler: StartHandler | null = null;
let stopHandler: StopHandler | null = null;
let state: VoiceTestState = { running: false, name: null };
const listeners = new Set<(s: VoiceTestState) => void>();

/** Registered by the chat field while it is mounted. */
export function setVoiceTestHandlers(handlers: { start: StartHandler; stop: StopHandler } | null): void {
  startHandler = handlers?.start ?? null;
  stopHandler = handlers?.stop ?? null;
  if (!handlers) setVoiceTestState({ running: false, name: null });
}

export function setVoiceTestState(next: VoiceTestState): void {
  state = next;
  listeners.forEach((l) => l(state));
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
