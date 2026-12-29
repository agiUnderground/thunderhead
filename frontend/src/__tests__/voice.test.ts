import { describe, it, expect, vi, afterEach } from 'vitest';
import {
  StreamingResampler,
  VoiceRecorder,
  encodeWavPcm16,
  resample,
  rms,
  TARGET_SAMPLE_RATE,
} from '../voice';

describe('voice audio helpers', () => {
  it('computes the RMS of a frame', () => {
    expect(rms(new Float32Array([]))).toBe(0);
    expect(rms(new Float32Array([0.5, -0.5, 0.5, -0.5]))).toBeCloseTo(0.5, 5);
  });

  it('downsamples 48 kHz to 16 kHz with linear interpolation', () => {
    // A ramp x[n] = n/48 sampled at 48 kHz should read k at 16 kHz.
    const input = new Float32Array(4800);
    for (let i = 0; i < input.length; i++) input[i] = i / 4800;
    const out = resample(input, 48000, 16000);
    expect(out.length).toBe(1600);
    expect(out[0]).toBeCloseTo(0, 5);
    expect(out[100]).toBeCloseTo(100 * 3 / 4800, 3);
  });

  it('streams the same resampling across chunks as one-shot', () => {
    const input = new Float32Array(4800);
    for (let i = 0; i < input.length; i++) input[i] = Math.sin(i / 20);
    const expected = resample(input, 48000, 16000);

    const sr = new StreamingResampler(48000, 16000);
    const parts: number[] = [];
    for (let off = 0; off < input.length; off += 1024) {
      const chunk = sr.push(input.subarray(off, Math.min(off + 1024, input.length)));
      for (const v of chunk) parts.push(v);
    }
    // The final sample may be deferred until the next chunk (it needs its right neighbour).
    expect(parts.length).toBeGreaterThanOrEqual(expected.length - 1);
    for (let i = 0; i < expected.length - 2; i++) {
      expect(parts[i]).toBeCloseTo(expected[i], 4);
    }
  });

  it('encodes a 16-bit mono PCM WAV header and samples', () => {
    const samples = new Float32Array([0, 0.5, -0.5, 1]);
    const wav = encodeWavPcm16(samples, TARGET_SAMPLE_RATE);
    const view = new DataView(wav.buffer);
    const str = (o: number, n: number) => String.fromCharCode(...wav.slice(o, o + n));
    expect(str(0, 4)).toBe('RIFF');
    expect(str(8, 4)).toBe('WAVE');
    expect(str(12, 4)).toBe('fmt ');
    expect(str(36, 4)).toBe('data');
    expect(view.getUint32(24, true)).toBe(16000);
    expect(view.getUint16(22, true)).toBe(1); // mono
    expect(view.getUint16(34, true)).toBe(16); // bits
    expect(view.getUint32(40, true)).toBe(samples.length * 2);
    expect(wav.length).toBe(44 + samples.length * 2);
    expect(view.getInt16(44, true)).toBe(0);
    expect(view.getInt16(46, true)).toBe(Math.trunc(0.5 * 0x7fff));
  });
});

class FakeProcessor {
  onaudioprocess: ((ev: any) => void) | null = null;
  connect() {}
  disconnect() {
    this.onaudioprocess = null;
  }
}

class FakeSource {
  connect() {}
  disconnect() {}
}

class FakeAudioContext {
  sampleRate = 48000;
  state = 'running';
  destination = {};
  processor!: FakeProcessor;
  createMediaStreamSource() {
    return new FakeSource();
  }
  createScriptProcessor() {
    this.processor = new FakeProcessor();
    return this.processor;
  }
  resume() {
    return Promise.resolve();
  }
  close() {
    return Promise.resolve();
  }
}

function loud16k(samples: number): Float32Array {
  const buf = new Float32Array(samples);
  for (let i = 0; i < samples; i++) buf[i] = 0.2 * Math.sin(i / 8);
  return buf;
}

async function waitFor(check: () => boolean, timeoutMs = 2000): Promise<void> {
  const start = Date.now();
  while (!check()) {
    if (Date.now() - start > timeoutMs) throw new Error('timed out waiting for condition');
    await wait(25);
  }
}

function loudFrame(frames = 4096): Float32Array {
  const buf = new Float32Array(frames);
  for (let i = 0; i < frames; i++) buf[i] = 0.2 * Math.sin(i / 8);
  return buf;
}

function silentFrame(frames = 4096): Float32Array {
  return new Float32Array(frames);
}

function feed(ctx: FakeAudioContext, samples: Float32Array) {
  ctx.processor.onaudioprocess?.({ inputBuffer: { getChannelData: () => samples } });
}

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

describe('VoiceRecorder', () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('streams interim text and commits a finished utterance on silence', async () => {
    const fetchMock = vi.fn(async () => new Response(JSON.stringify({ text: 'open the file manager' }), { status: 200 }));
    vi.stubGlobal('fetch', fetchMock);

    let ctx: FakeAudioContext | null = null;
    const transcripts: string[] = [];
    const utterances: string[] = [];
    const rec = new VoiceRecorder(
      {
        apiBase: 'http://localhost:8080',
        stream: {} as MediaStream,
        createAudioContext: () => {
          ctx = new FakeAudioContext();
          return ctx as unknown as AudioContext;
        },
        stepMs: 20,
        silenceMs: 90,
        maxUtteranceMs: 5000,
      },
      {
        onTranscript: (t) => transcripts.push(t),
        onUtterance: (t) => utterances.push(t),
        onError: () => {},
      },
    );

    await rec.start();
    expect(ctx).not.toBeNull();
    // ~600 ms of speech (7 frames at 48 kHz → 7 × 85 ms, above MIN_WINDOW_MS).
    for (let i = 0; i < 7; i++) feed(ctx!, loudFrame());
    await wait(60);
    expect(transcripts).toContain('open the file manager');
    expect(fetchMock).toHaveBeenCalled();
    const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe('http://localhost:8080/api/transcribe');
    expect(init.method).toBe('POST');

    // Silence (2 frames = ~170 ms > 90 ms) finishes the utterance.
    feed(ctx!, silentFrame());
    feed(ctx!, silentFrame());
    await wait(60);
    expect(utterances).toEqual(['open the file manager']);

    rec.stop();
  });

  it('flushAndStop commits the remaining audio (emulated mic end of file)', async () => {
    const fetchMock = vi.fn(async () => new Response(JSON.stringify({ text: 'ask what you can do' }), { status: 200 }));
    vi.stubGlobal('fetch', fetchMock);

    let ctx: FakeAudioContext | null = null;
    const utterances: string[] = [];
    const rec = new VoiceRecorder(
      {
        apiBase: 'http://localhost:8080',
        stream: {} as MediaStream,
        createAudioContext: () => {
          ctx = new FakeAudioContext();
          return ctx as unknown as AudioContext;
        },
        stepMs: 10000, // never ticks during the test: only flushAndStop sends
        silenceMs: 5000,
        maxUtteranceMs: 60000,
      },
      {
        onTranscript: () => {},
        onUtterance: (t) => utterances.push(t),
        onError: () => {},
      },
    );

    await rec.start();
    for (let i = 0; i < 7; i++) feed(ctx!, loudFrame());
    await rec.flushAndStop();
    expect(utterances).toEqual(['ask what you can do']);
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it('stop() drops a result that arrives after the user stopped', async () => {
    let resolveFetch: ((r: Response) => void) | null = null;
    const fetchMock = vi.fn(
      () =>
        new Promise<Response>((resolve) => {
          resolveFetch = resolve;
        }),
    );
    vi.stubGlobal('fetch', fetchMock);
    let ctx: FakeAudioContext | null = null;
    const transcripts: string[] = [];
    const utterances: string[] = [];
    const rec = new VoiceRecorder(
      {
        apiBase: 'http://localhost:8080',
        stream: {} as MediaStream,
        createAudioContext: () => {
          ctx = new FakeAudioContext();
          return ctx as unknown as AudioContext;
        },
        stepMs: 20,
        silenceMs: 5000,
        maxUtteranceMs: 60000,
      },
      {
        onTranscript: (t) => transcripts.push(t),
        onUtterance: (t) => utterances.push(t),
        onError: () => {},
      },
    );
    await rec.start();
    for (let i = 0; i < 7; i++) feed(ctx!, loudFrame());
    await wait(60);
    expect(fetchMock).toHaveBeenCalled();
    rec.stop();
    resolveFetch?.(new Response(JSON.stringify({ text: 'late text' }), { status: 200 }));
    await wait(80);
    expect(transcripts).toEqual([]);
    expect(utterances).toEqual([]);
  });

  it('reports transcription errors once', async () => {
    const fetchMock = vi.fn(async () => new Response(JSON.stringify({ error: 'model not downloaded' }), { status: 503 }));
    vi.stubGlobal('fetch', fetchMock);
    let ctx: FakeAudioContext | null = null;
    const errors: string[] = [];
    const rec = new VoiceRecorder(
      {
        apiBase: 'http://localhost:8080',
        stream: {} as MediaStream,
        createAudioContext: () => {
          ctx = new FakeAudioContext();
          return ctx as unknown as AudioContext;
        },
        stepMs: 20,
        silenceMs: 1000,
        maxUtteranceMs: 5000,
      },
      {
        onTranscript: () => {},
        onUtterance: () => {},
        onError: (m) => errors.push(m),
      },
    );
    await rec.start();
    for (let i = 0; i < 7; i++) feed(ctx!, loudFrame());
    await wait(60);
    for (let i = 0; i < 3; i++) feed(ctx!, loudFrame());
    await wait(60);
    rec.stop();
    expect(errors.length).toBe(1);
    expect(errors[0]).toContain('model not downloaded');
  });

  it('uses the AudioContext the caller created in the click gesture', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify({ text: '' }), { status: 200 })));
    const ctx = new FakeAudioContext();
    let made = 0;
    const rec = new VoiceRecorder(
      {
        apiBase: 'http://localhost:8080',
        stream: {} as MediaStream,
        audioContext: ctx as unknown as AudioContext,
        createAudioContext: () => {
          made++;
          return new FakeAudioContext() as unknown as AudioContext;
        },
        stepMs: 20,
        silenceMs: 1000,
      },
      { onTranscript: () => {}, onUtterance: () => {}, onError: () => {} },
    );
    await rec.start();
    expect(made).toBe(0); // the caller's context is the one wired up
    feed(ctx, loudFrame());
    rec.stop();
  });

  it('file mode feeds decoded audio through the speech gate and commits on playback end (no AudioContext)', async () => {
    const fetchMock = vi.fn(async () => new Response(JSON.stringify({ text: 'turn on the lights' }), { status: 200 }));
    vi.stubGlobal('fetch', fetchMock);
    const utterances: string[] = [];
    let ended = 0;
    let createCalls = 0;
    const rec = new VoiceRecorder(
      {
        apiBase: 'http://localhost:8080',
        file: {} as File,
        decodeFile: async () => ({ samples: loud16k(16000 * 0.8), durationSec: 0.8 }),
        createAudioContext: () => {
          createCalls++;
          return new FakeAudioContext() as unknown as AudioContext;
        },
        stepMs: 50,
        silenceMs: 10000,
        maxUtteranceMs: 60000,
      },
      {
        onTranscript: () => {},
        onUtterance: (t) => utterances.push(t),
        onError: (m) => {
          throw new Error('unexpected error: ' + m);
        },
        onPlaybackEnded: () => {
          ended++;
          void rec.flushAndStop();
        },
      },
    );
    await rec.start();
    expect(rec.durationSec).toBeCloseTo(0.8, 2);
    expect(createCalls).toBe(0); // emulated mic never needs WebAudio
    await waitFor(() => ended === 1, 3000);
    await waitFor(() => utterances.length === 1, 1500);
    expect(utterances).toEqual(['turn on the lights']);
    expect(fetchMock).toHaveBeenCalled();
  });

  it('stop() during file decoding cancels the emulated test', async () => {
    const fetchMock = vi.fn(async () => new Response(JSON.stringify({ text: 'should not happen' }), { status: 200 }));
    vi.stubGlobal('fetch', fetchMock);
    let resolveDecode: ((d: { samples: Float32Array; durationSec: number }) => void) | null = null;
    let ended = 0;
    const rec = new VoiceRecorder(
      {
        apiBase: 'http://localhost:8080',
        file: {} as File,
        decodeFile: () =>
          new Promise((resolve) => {
            resolveDecode = resolve;
          }),
        stepMs: 20,
        silenceMs: 1000,
      },
      {
        onTranscript: () => {},
        onUtterance: () => {},
        onError: () => {},
        onPlaybackEnded: () => {
          ended++;
        },
      },
    );
    const starting = rec.start();
    rec.stop();
    resolveDecode?.({ samples: loud16k(16000), durationSec: 1 });
    await starting;
    await wait(150);
    expect(ended).toBe(0);
    expect(fetchMock).not.toHaveBeenCalled();
  });
});
