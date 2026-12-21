/**
 * Where the session's live frames come from: the host screenshot, or what the
 * concept-space engine sees — its latest observation with every prober's
 * evidence outlined, and optionally the pixels the probers read. A tiny
 * module-level store so the session stream and the settings debug tab agree
 * without threading props through the whole tree.
 */

let engineView = false;
let showPixels = false;
const listeners = new Set<() => void>();

export const isEngineView = () => engineView;
export const isShowProbedPixels = () => showPixels;

export const setEngineView = (on: boolean) => {
  if (on === engineView) return;
  engineView = on;
  listeners.forEach(l => l());
};

export const setShowProbedPixels = (on: boolean) => {
  if (on === showPixels) return;
  showPixels = on;
  if (engineView) listeners.forEach(l => l());
};

export const subscribeEngineView = (l: () => void): (() => void) => {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
};

/** The endpoint the session image is fetched from (relative to the host). */
export const sessionFrameEndpoint = (base: string): string =>
  engineView ? `concept-space/frame?overlay=1&live=1${showPixels ? '&pixels=1' : ''}&t=${Date.now()}` : base;

/** The poll interval of the session stream: the engine view is a full
 *  observation per frame, so it runs slower than the raw screenshot. */
export const sessionFrameIntervalMs = (fps: number): number => (engineView ? 500 : 1000 / Math.max(1, fps));
