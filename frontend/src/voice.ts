/**
 * Local voice input.
 *
 * Captures microphone audio in the browser (or a MediaStream created from an
 * audio file, which is how the Settings → Voice test emulates a microphone),
 * converts it to 16 kHz mono PCM WAV and posts short windows to the backend's
 * /api/transcribe endpoint, where whisper.cpp (CPU only, English only)
 * transcribes it. Interim text is reported as it arrives; a pause (or a very
 * long utterance) finishes the utterance, which the chat field then sends as
 * one task — the same behavior the browser SpeechRecognition used to have.
 */

export const TARGET_SAMPLE_RATE = 16000;

/** RMS amplitude (normalized [-1, 1]) above which a frame counts as speech. */
export const SPEECH_RMS_THRESHOLD = 0.012;
/** Pause after the last speech frame that ends an utterance (ms). */
export const SILENCE_MS = 850;
/** Cadence of transcription windows while someone is speaking (ms). */
export const STEP_MS = 900;
/** Longest single utterance sent in one request (ms). */
export const MAX_UTTERANCE_MS = 14000;
/** Minimum buffered audio before a window is sent (ms). */
export const MIN_WINDOW_MS = 350;

const SAMPLES_PER_MS = TARGET_SAMPLE_RATE / 1000;
/** Audio kept while waiting for speech to start (ms). */
const PREROLL_MS = 500;
const PREROLL_SAMPLES = Math.round(PREROLL_MS * SAMPLES_PER_MS);

/** Root-mean-square amplitude of a frame (normalized to [-1, 1]). */
export function rms(samples: Float32Array): number {
  if (samples.length === 0) return 0;
  let sum = 0;
  for (let i = 0; i < samples.length; i++) sum += samples[i] * samples[i];
  return Math.sqrt(sum / samples.length);
}

/**
 * Streaming linear resampler: feeds chunks at the AudioContext sample rate and
 * returns 16 kHz samples, carrying the fractional position across chunk
 * boundaries so there is no discontinuity at every buffer edge.
 */
export class StreamingResampler {
  private step: number;
  private pos = 0;
  private consumed = 0;
  private last = 0;

  constructor(private fromRate: number, private toRate: number = TARGET_SAMPLE_RATE) {
    this.step = fromRate / toRate;
  }

  push(input: Float32Array): Float32Array {
    if (input.length === 0) return input;
    if (this.fromRate === this.toRate) {
      this.consumed += input.length;
      this.last = input[input.length - 1];
      return input;
    }
    const base = this.consumed;
    const end = base + input.length;
    const out: number[] = [];
    // Only interpolate where both neighbours are already in this chunk;
    // positions whose right neighbour is in the next chunk wait for it.
    while (this.pos + 1 < end) {
      const i = Math.floor(this.pos);
      const frac = this.pos - i;
      const a = i < base ? this.last : input[i - base];
      const b = input[i + 1 - base];
      out.push(a + (b - a) * frac);
      this.pos += this.step;
    }
    this.last = input[input.length - 1];
    this.consumed = end;
    return Float32Array.from(out);
  }
}

/** Resamples one non-streaming buffer (linear interpolation). */
export function resample(input: Float32Array, fromRate: number, toRate: number = TARGET_SAMPLE_RATE): Float32Array {
  if (fromRate === toRate || input.length === 0) return input;
  const ratio = fromRate / toRate;
  const outLen = Math.max(1, Math.floor(input.length / ratio));
  const out = new Float32Array(outLen);
  for (let i = 0; i < outLen; i++) {
    const pos = i * ratio;
    const i0 = Math.floor(pos);
    const frac = pos - i0;
    const s0 = input[Math.min(i0, input.length - 1)];
    const s1 = input[Math.min(i0 + 1, input.length - 1)];
    out[i] = s0 + (s1 - s0) * frac;
  }
  return out;
}

/** Encodes mono float samples as a 16-bit PCM WAV file. */
export function encodeWavPcm16(samples: Float32Array, sampleRate: number = TARGET_SAMPLE_RATE): Uint8Array {
  const dataBytes = samples.length * 2;
  const buf = new ArrayBuffer(44 + dataBytes);
  const view = new DataView(buf);
  const writeStr = (off: number, s: string) => {
    for (let i = 0; i < s.length; i++) view.setUint8(off + i, s.charCodeAt(i));
  };
  writeStr(0, 'RIFF');
  view.setUint32(4, 36 + dataBytes, true);
  writeStr(8, 'WAVE');
  writeStr(12, 'fmt ');
  view.setUint32(16, 16, true); // fmt chunk size
  view.setUint16(20, 1, true); // PCM
  view.setUint16(22, 1, true); // mono
  view.setUint32(24, sampleRate, true);
  view.setUint32(28, sampleRate * 2, true); // byte rate
  view.setUint16(32, 2, true); // block align
  view.setUint16(34, 16, true); // bits per sample
  writeStr(36, 'data');
  view.setUint32(40, dataBytes, true);
  let off = 44;
  for (let i = 0; i < samples.length; i++) {
    const s = Math.max(-1, Math.min(1, samples[i]));
    view.setInt16(off, s < 0 ? s * 0x8000 : s * 0x7fff, true);
    off += 2;
  }
  return new Uint8Array(buf);
}

export interface TranscribeOptions {
  apiBase: string;
  token?: string;
  wav: Uint8Array;
  signal?: AbortSignal;
}

/** Posts one WAV window to the backend and returns the transcribed text. */
export async function transcribeWav(opts: TranscribeOptions): Promise<string> {
  const form = new FormData();
  const wavBytes = new Uint8Array(opts.wav);
  form.append('file', new Blob([wavBytes], { type: 'audio/wav' }), 'audio.wav');
  const headers: Record<string, string> = {};
  if (opts.token) headers['Authorization'] = `Bearer ${opts.token}`;
  const res = await fetch(`${opts.apiBase.replace(/\/+$/, '')}/api/transcribe`, {
    method: 'POST',
    body: form,
    headers,
    credentials: 'include',
    signal: opts.signal,
  });
  if (!res.ok) {
    let msg = `HTTP ${res.status}`;
    try {
      const data = await res.json();
      if (data?.error) msg = String(data.error);
    } catch {
      /* not JSON */
    }
    throw new Error(msg);
  }
  const data = await res.json();
  return String(data?.text ?? '').trim();
}

export interface VoiceRecorderCallbacks {
  /** Latest partial text of the utterance being spoken. */
  onTranscript: (text: string) => void;
  /** A finished utterance (a pause or the end of the audio): send it as a task. */
  onUtterance: (text: string) => void;
  /** A user-visible problem (transcription request failed, etc.). */
  onError: (message: string) => void;
}

export interface VoiceRecorderOptions {
  apiBase: string;
  token?: string;
  /** Use this stream instead of the microphone (the emulated-mic test). */
  stream?: MediaStream;
  /** Test hook to replace the AudioContext. */
  createAudioContext?: () => AudioContext;
  stepMs?: number;
  silenceMs?: number;
  maxUtteranceMs?: number;
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => window.setTimeout(resolve, ms));
}

function errMessage(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

export class VoiceRecorder {
  private callbacks: VoiceRecorderCallbacks;
  private apiBase: string;
  private token: string;
  private stepMs: number;
  private silenceMs: number;
  private maxUtteranceMs: number;

  private stream: MediaStream | null = null;
  private ownsStream = false;
  private ctx: AudioContext | null = null;
  private source: MediaStreamAudioSourceNode | null = null;
  private processor: ScriptProcessorNode | null = null;
  private resampler: StreamingResampler | null = null;

  private chunks: Float32Array[] = [];
  private totalSamples = 0; // 16 kHz samples in the current utterance buffer
  private lastSpeechSample = 0;
  private speechDetected = false;
  private interim = '';
  private listening = false;
  private loopPromise: Promise<void> | null = null;
  private errorReported = false;
  private initialStream: MediaStream | null;
  private createAudioContext: (() => AudioContext) | null;

  constructor(opts: VoiceRecorderOptions, callbacks: VoiceRecorderCallbacks) {
    this.apiBase = opts.apiBase;
    this.token = opts.token ?? '';
    this.callbacks = callbacks;
    this.stepMs = opts.stepMs ?? STEP_MS;
    this.silenceMs = opts.silenceMs ?? SILENCE_MS;
    this.maxUtteranceMs = opts.maxUtteranceMs ?? MAX_UTTERANCE_MS;
    this.initialStream = opts.stream ?? null;
    this.createAudioContext = opts.createAudioContext ?? null;
  }

  get isListening(): boolean {
    return this.listening;
  }

  /** Acquires the microphone (unless a stream was supplied) and starts listening. */
  async start(): Promise<void> {
    if (this.listening) return;
    let stream = this.initialStream;
    if (!stream) {
      stream = await navigator.mediaDevices.getUserMedia({
        audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true },
      });
      this.ownsStream = true;
    }
    this.stream = stream;

    const ctx: AudioContext = this.createAudioContext
      ? this.createAudioContext()
      : new (window.AudioContext || (window as any).webkitAudioContext)();
    this.ctx = ctx;
    this.resampler = new StreamingResampler(ctx.sampleRate, TARGET_SAMPLE_RATE);

    const source = ctx.createMediaStreamSource(stream);
    const processor = ctx.createScriptProcessor(4096, 1, 1);
    this.source = source;
    this.processor = processor;
    processor.onaudioprocess = (ev: AudioProcessingEvent) => {
      if (!this.listening) return;
      const input = ev.inputBuffer.getChannelData(0);
      this.handleFrame(input);
    };
    source.connect(processor);
    // A ScriptProcessorNode only fires while connected to a destination. Its
    // output buffer stays silent (we never write to it), so nothing is played
    // back through the speakers.
    processor.connect(ctx.destination);

    if (ctx.state === 'suspended') {
      try {
        await ctx.resume();
      } catch {
        /* ignore; frames will start when the browser allows audio */
      }
    }

    this.listening = true;
    this.loopPromise = this.runLoop();
  }

  /** Stops listening; text already transcribed stays in the chat field (no task). */
  stop(): void {
    this.listening = false;
    this.teardown();
  }

  /**
   * Stops listening and commits whatever was said since the last pause as an
   * utterance (used by the emulated-mic test when the audio file ends).
   */
  async flushAndStop(): Promise<void> {
    this.listening = false;
    if (this.loopPromise) {
      try {
        await this.loopPromise;
      } catch {
        /* loop errors are reported through onError */
      }
      this.loopPromise = null;
    }
    if (this.speechDetected && this.totalSamples > 0) {
      const pcm = this.snapshotPcm();
      let text = this.interim;
      if (pcm.length >= MIN_WINDOW_MS * SAMPLES_PER_MS) {
        const fresh = await this.transcribe(pcm);
        if (fresh) text = fresh;
      }
      const finalText = text.trim();
      this.resetUtterance();
      if (finalText) this.callbacks.onUtterance(finalText);
    }
    this.teardown();
  }

  private handleFrame(input: Float32Array) {
    if (!this.resampler) return;
    const pcm16k = this.resampler.push(input);
    if (pcm16k.length === 0) return;
    // getChannelData returns a view the audio engine reuses: keep a copy.
    const copy = new Float32Array(pcm16k.length);
    copy.set(pcm16k);
    this.chunks.push(copy);
    this.totalSamples += copy.length;
    if (rms(copy) >= SPEECH_RMS_THRESHOLD) {
      this.lastSpeechSample = this.totalSamples;
      this.speechDetected = true;
    }
    // Before speech starts, keep only a short pre-roll: an idle open
    // microphone must not grow the buffer without bound (and the pre-roll
    // keeps the first syllable from being cut off).
    if (!this.speechDetected && this.totalSamples > PREROLL_SAMPLES) {
      this.consumeSamples(this.totalSamples - PREROLL_SAMPLES);
    }
  }

  private snapshotPcm(): Float32Array {
    const out = new Float32Array(this.totalSamples);
    let off = 0;
    for (const c of this.chunks) {
      out.set(c, off);
      off += c.length;
    }
    return out;
  }

  /** Drops the first n samples from the buffer (after they were committed). */
  private consumeSamples(n: number) {
    let left = n;
    while (left > 0 && this.chunks.length > 0) {
      const head = this.chunks[0];
      if (head.length <= left) {
        left -= head.length;
        this.chunks.shift();
      } else {
        this.chunks[0] = head.subarray(left);
        left = 0;
      }
    }
    this.totalSamples = Math.max(0, this.totalSamples - n);
    this.lastSpeechSample = Math.max(0, this.lastSpeechSample - n);
  }

  private resetUtterance() {
    this.chunks = [];
    this.totalSamples = 0;
    this.lastSpeechSample = 0;
    this.speechDetected = false;
    this.interim = '';
  }

  private async transcribe(pcm: Float32Array): Promise<string> {
    const wav = encodeWavPcm16(pcm, TARGET_SAMPLE_RATE);
    try {
      return await transcribeWav({ apiBase: this.apiBase, token: this.token, wav });
    } catch (e) {
      if (!this.errorReported) {
        this.errorReported = true;
        this.callbacks.onError(errMessage(e));
      }
      return '';
    }
  }

  private async runLoop(): Promise<void> {
    while (this.listening) {
      const started = performance.now();
      try {
        await this.step();
      } catch (e) {
        if (!this.errorReported) {
          this.errorReported = true;
          this.callbacks.onError(errMessage(e));
        }
      }
      const elapsed = performance.now() - started;
      await this.waitStep(elapsed);
    }
  }

  /** Waits out the rest of the step cadence, waking promptly when stopped. */
  private async waitStep(elapsedMs: number): Promise<void> {
    let remaining = this.stepMs - elapsedMs;
    while (remaining > 0 && this.listening) {
      const slice = Math.min(50, remaining);
      await sleep(slice);
      remaining -= slice;
    }
  }

  private async step(): Promise<void> {
    if (!this.listening || !this.speechDetected || this.totalSamples === 0) return;
    const durationMs = this.totalSamples / SAMPLES_PER_MS;
    const silenceForMs = (this.totalSamples - this.lastSpeechSample) / SAMPLES_PER_MS;
    const finalize = silenceForMs >= this.silenceMs || durationMs >= this.maxUtteranceMs;

    if (!finalize && durationMs < MIN_WINDOW_MS) return;

    // Snapshot before awaiting: audio keeps arriving while whisper runs.
    const pcm = this.snapshotPcm();
    if (pcm.length < MIN_WINDOW_MS * SAMPLES_PER_MS) return;
    const text = await this.transcribe(pcm);

    if (finalize) {
      const finalText = (text || this.interim).trim();
      // Only consume the audio that was transcribed; anything captured while
      // the request ran stays in the buffer for the next utterance.
      this.consumeSamples(pcm.length);
      this.interim = '';
      if (this.totalSamples === 0) {
        this.resetUtterance();
      } else {
        // Audio arrived while the final request was running; keep its speech
        // marker so the next utterance is detected correctly.
        this.speechDetected = this.lastSpeechSample > 0;
      }
      if (finalText) this.callbacks.onUtterance(finalText);
      return;
    }

    if (text && text !== this.interim) {
      this.interim = text;
      this.callbacks.onTranscript(text);
    }
  }

  private teardown() {
    if (this.processor) {
      try {
        this.processor.onaudioprocess = null;
        this.processor.disconnect();
      } catch {
        /* already disconnected */
      }
      this.processor = null;
    }
    if (this.source) {
      try {
        this.source.disconnect();
      } catch {
        /* already disconnected */
      }
      this.source = null;
    }
    if (this.ctx) {
      try {
        void this.ctx.close();
      } catch {
        /* already closed */
      }
      this.ctx = null;
    }
    if (this.stream && this.ownsStream) {
      this.stream.getTracks().forEach((t) => t.stop());
    }
    this.stream = null;
    this.resampler = null;
  }
}
