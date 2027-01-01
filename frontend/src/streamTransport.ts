// Transport of the session video stream (orthogonal to the frame mode):
//  - http:   the full-screenshot poll (/screenshot) or the /ws/video delta WS
//  - webrtc: the same frames over a WebRTC data channel (/ws/webrtc)
// The toolbar's transport toggle shows the measured delay of each transport:
// the HTTP frame-fetch duration and the WebRTC data-channel ping RTT, both
// smoothed with an exponential moving average.

export type StreamTransport = 'http' | 'webrtc';

export const STREAM_TRANSPORT_STORAGE_KEY = 'thunderhead.streamTransport';

/** The remembered transport; HTTP (today's behaviour) unless WebRTC was picked. */
export function loadStreamTransport(): StreamTransport {
  try {
    return localStorage.getItem(STREAM_TRANSPORT_STORAGE_KEY) === 'webrtc' ? 'webrtc' : 'http';
  } catch {
    return 'http';
  }
}

export function saveStreamTransport(transport: StreamTransport): void {
  try {
    localStorage.setItem(STREAM_TRANSPORT_STORAGE_KEY, transport);
  } catch {
    /* storage unavailable: keep the in-memory toggle */
  }
}

/** Weight of a new sample in the delay EMA (0 < alpha <= 1). */
export const DELAY_EMA_ALPHA = 0.3;

/** Next exponential moving average; the first sample is the average itself. */
export function nextEma(prev: number | null, sample: number): number {
  if (prev === null) return sample;
  return prev + DELAY_EMA_ALPHA * (sample - prev);
}
