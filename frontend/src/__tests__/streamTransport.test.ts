import { describe, expect, it } from 'vitest';
import { DELAY_EMA_ALPHA, nextEma, loadStreamTransport, saveStreamTransport } from '../streamTransport';

describe('streamTransport', () => {
  it('defaults to webrtc and remembers an explicit http', () => {
    localStorage.clear();
    expect(loadStreamTransport()).toBe('webrtc');
    saveStreamTransport('http');
    expect(loadStreamTransport()).toBe('http');
    saveStreamTransport('webrtc');
    expect(loadStreamTransport()).toBe('webrtc');
    localStorage.setItem('thunderhead.streamTransport', 'bogus');
    expect(loadStreamTransport()).toBe('webrtc');
  });

  it('smooths delay samples with an EMA', () => {
    expect(nextEma(null, 10)).toBe(10);
    const next = nextEma(10, 20);
    expect(next).toBeCloseTo(10 + DELAY_EMA_ALPHA * 10);
    // Converges to the steady sample.
    let v = 0;
    for (let i = 0; i < 100; i++) v = nextEma(v, 5);
    expect(v).toBeCloseTo(5, 2);
  });
});
