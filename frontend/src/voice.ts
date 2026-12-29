/**
 * Local voice input.
 *
 * Captures microphone audio in the browser (or, for the Settings → Voice
 * test, feeds a decoded audio file through the same pipeline at real-time
 * pace to emulate a microphone), converts it to 16 kHz mono PCM WAV and posts
 * short windows to the backend's /api/transcribe endpoint, where whisper.cpp
 * (CPU only, English only) transcribes it. Interim text is reported as it
 * arrives; a pause (or a very long utterance) finishes the utterance, which
 * the chat field then sends as one task — the same behavior the browser
 * SpeechRecognition used to have.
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
export const MIN_WINDOW_MS = 500;
/** At the end of an utterance, reuse the last interim if less new audio arrived (ms). */
export const MIN_FINAL_NEW_MS = 800;

const SAMPLES_PER_MS = TARGET_SAMPLE_RATE / 1000;
/** Audio kept while waiting for speech to start (ms). */
const PREROLL_MS = 500;
const PREROLL_SAMPLES = Math.round(PREROLL_MS * SAMPLES_PER_MS);

// AudioWorklet source (loaded from a Blob URL). It collects the microphone
// stream on the audio thread into 4096-sample blocks and posts them over; a
// ScriptProcessorNode runs on the main thread and drops blocks whenever the UI
// is busy, which glitches the audio and confuses Whisper.
const PCM_TAP_WORKLET = `
class PcmTapProcessor extends AudioWorkletProcessor {
  constructor() {
    super();
    this.buf = new Float32Array(4096);
    this.len = 0;
  }
  process(inputs) {
    const ch = inputs[0] && inputs[0][0];
    if (ch) {
      let off = 0;
      while (off < ch.length) {
        const n = Math.min(ch.length - off, this.buf.length - this.len);
        this.buf.set(ch.subarray(off, off + n), this.len);
        this.len += n;
        off += n;
        if (this.len === this.buf.length) {
          const out = this.buf.slice();
          this.port.postMessage(out, [out.buffer]);
          this.len = 0;
        }
      }
    }
    return true;
  }
}
registerProcessor('pcm-tap', PcmTapProcessor);
`;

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

export interface DecodedAudio {
  /** Mono PCM at TARGET_SAMPLE_RATE (16 kHz). */
  samples: Float32Array;
  /** Length of the audio in seconds. */
  durationSec: number;
}

/**
 * Decodes an audio file to 16 kHz mono PCM entirely in the browser — no
 * playback, no MediaStream, no autoplay permission. Uses an
 * OfflineAudioContext: decoding works even when regular AudioContexts are
 * blocked/suspended (Firefox never lets a suspended context start playing
 * without a fresh user gesture) and it needs none.
 */
export async function decodeAudioFileTo16k(file: File): Promise<DecodedAudio> {
  const Offline: any =
    typeof window !== 'undefined' &&
    ((window as any).OfflineAudioContext || (window as any).webkitOfflineAudioContext);
  if (!Offline) throw new Error('This browser cannot decode audio files (OfflineAudioContext is unavailable).');
  const bytes = await file.arrayBuffer();
  // decodeAudioData only needs a context object, not a rendered graph.
  const ctx: BaseAudioContext = new Offline(1, 1, 44100);
  const buffer: AudioBuffer = await ctx.decodeAudioData(bytes);
  const channels = buffer.numberOfChannels;
  const mono = new Float32Array(buffer.length);
  for (let c = 0; c < channels; c++) {
    const data = buffer.getChannelData(c);
    for (let i = 0; i < buffer.length; i++) mono[i] += data[i];
  }
  if (channels > 1) {
    for (let i = 0; i < mono.length; i++) mono[i] /= channels;
  }
  return {
    samples: resample(mono, buffer.sampleRate, TARGET_SAMPLE_RATE),
    durationSec: buffer.duration,
  };
}

export interface VoiceRecorderCallbacks {
  /** Latest partial text of the utterance being spoken. */
  onTranscript: (text: string) => void;
  /** A finished utterance (a pause or the end of the audio): send it as a task. */
  onUtterance: (text: string) => void;
  /** A user-visible problem (transcription request failed, etc.). */
  onError: (message: string) => void;
  /** Emulated-file mode: the file finished playing (the recorder still holds the tail). */
  onPlaybackEnded?: () => void;
}

export interface VoiceRecorderOptions {
  apiBase: string;
  token?: string;
  /** Use this stream instead of the microphone. */
  stream?: MediaStream;
  /**
   * Emulated microphone: the file is decoded in the browser and pushed
   * through the same speech gate / windowing / transcription pipeline as
   * microphone audio, at real-time pace. It never touches an AudioContext,
   * so it works even when the browser blocks audio output.
   */
  file?: File;
  /**
   * AudioContext created synchronously by the caller inside the click
   * gesture. Firefox discards the user activation after the first `await`,
   * and a context created afterwards stays suspended forever.
   */
  audioContext?: AudioContext;
  /** Test hook to replace the AudioContext. */
  createAudioContext?: () => AudioContext;
  /** Test hook to replace audio-file decoding. */
  decodeFile?: (file: File) => Promise<DecodedAudio>;
  stepMs?: number;
  silenceMs?: number;
  maxUtteranceMs?: number;
  /** RMS above which a frame counts as speech (lower for quiet files). */
  speechThreshold?: number;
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
  private speechThreshold: number;

  private stream: MediaStream | null = null;
  private ownsStream = false;
  private ctx: AudioContext | null = null;
  private source: MediaStreamAudioSourceNode | null = null;
  private _durationSec = 0;
  private processor: ScriptProcessorNode | null = null;
  private workletNode: AudioWorkletNode | null = null;
  private resampler: StreamingResampler | null = null;
  private suspendedTimer: number | null = null;

  private chunks: Float32Array[] = [];
  private totalSamples = 0; // 16 kHz samples in the current utterance buffer
  private lastSpeechSample = 0;
  private speechDetected = false;
  private interim = '';
  /** Buffer length (16 kHz samples) covered by the last transcription request. */
  private lastSentSamples = 0;
  /** Duration of the last transcription request (ms), for the adaptive cadence. */
  private lastInferenceMs = 0;
  private listening = false;
  /** Set by stop(): in-flight results are dropped (and their request aborted). */
  private cancelled = false;
  private abortCtrl: AbortController | null = null;
  private loopPromise: Promise<void> | null = null;
  private errorReported = false;
  private initialStream: MediaStream | null;
  private initialFile: File | null;
  private initialContext: AudioContext | null;
  private createAudioContext: (() => AudioContext) | null;
  private decodeFile: (file: File) => Promise<DecodedAudio>;

  constructor(opts: VoiceRecorderOptions, callbacks: VoiceRecorderCallbacks) {
    this.apiBase = opts.apiBase;
    this.token = opts.token ?? '';
    this.callbacks = callbacks;
    this.stepMs = opts.stepMs ?? STEP_MS;
    this.silenceMs = opts.silenceMs ?? SILENCE_MS;
    this.maxUtteranceMs = opts.maxUtteranceMs ?? MAX_UTTERANCE_MS;
    this.speechThreshold = opts.speechThreshold ?? SPEECH_RMS_THRESHOLD;
    this.initialStream = opts.stream ?? null;
    this.initialFile = opts.file ?? null;
    this.initialContext = opts.audioContext ?? null;
    this.createAudioContext = opts.createAudioContext ?? null;
    this.decodeFile = opts.decodeFile ?? decodeAudioFileTo16k;
  }

  get isListening(): boolean {
    return this.listening;
  }

  /** Length of the emulated file in seconds (0 for a microphone recording). */
  get durationSec(): number {
    return this._durationSec;
  }

  /** Acquires the microphone (or feeds the emulated file) and starts listening. */
  async start(): Promise<void> {
    if (this.listening) return;
    this.cancelled = false;
    this._durationSec = 0;
    try {
      if (this.initialFile) {
        await this.startFileMode();
      } else {
        await this.startMicMode();
      }
    } catch (e) {
      // The caller (or a stop() racing with startup) may have already torn
      // down; make sure nothing (context, mic tracks) is left behind.
      this.teardown();
      throw e;
    }
  }

  /**
   * Emulated microphone: decode the file and push its 16 kHz samples into
   * the speech gate in 50 ms blocks on a wall-clock schedule. Same cadence,
   * same windowing, same Whisper requests as a microphone — but no
   * AudioContext, no MediaStream, no autoplay permission and no audio device,
   * so it behaves identically in Chrome, Brave and Firefox (and headless).
   */
  private async startFileMode(): Promise<void> {
    const decoded = await this.decodeFile(this.initialFile!);
    if (this.cancelled) return;
    this._durationSec = decoded.durationSec;
    this.listening = true;
    this.loopPromise = this.runLoop();
    void this.playFile(decoded.samples).catch((e) => this.reportError(e));
  }

  private async playFile(samples: Float32Array): Promise<void> {
    const blockSamples = Math.max(1, Math.round(TARGET_SAMPLE_RATE * 0.05));
    const t0 = performance.now();
    let off = 0;
    while (off < samples.length && this.listening && !this.cancelled) {
      const dueMs = (off / TARGET_SAMPLE_RATE) * 1000;
      let remaining = dueMs - (performance.now() - t0);
      while (remaining > 0 && this.listening && !this.cancelled) {
        await sleep(Math.min(remaining, 50));
        remaining = dueMs - (performance.now() - t0);
      }
      if (!this.listening || this.cancelled) return;
      const n = Math.min(blockSamples, samples.length - off);
      this.pushPcm16k(samples.subarray(off, off + n));
      off += n;
    }
    if (this.cancelled || !this.listening) return;
    this.callbacks.onPlaybackEnded?.();
  }

  private async startMicMode(): Promise<void> {
    const ctx: AudioContext =
      this.initialContext ??
      (this.createAudioContext
        ? this.createAudioContext()
        : new (window.AudioContext || (window as any).webkitAudioContext)());
    this.ctx = ctx;
    this.resampler = new StreamingResampler(ctx.sampleRate, TARGET_SAMPLE_RATE);
    // Never await resume(): a context the browser refuses to start (autoplay
    // policy, no audio device, headless) would hang startup forever instead
    // of failing visibly.
    if (ctx.state === 'suspended') void ctx.resume().catch(() => {});

    let stream = this.initialStream;
    if (!stream) {
      const got = await navigator.mediaDevices.getUserMedia({
        audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true },
      });
      if (this.cancelled) {
        got.getTracks().forEach((t) => t.stop());
        return;
      }
      stream = got;
      this.ownsStream = true;
    }
    this.stream = stream;
    if (this.cancelled) return;

    const source = ctx.createMediaStreamSource(stream);
    this.source = source;
    this.listening = true;
    await this.attachTap(ctx, source);
    if (this.cancelled) return;

    if (ctx.state === 'suspended') void ctx.resume().catch(() => {});
    this.watchSuspended(ctx);
    this.loopPromise = this.runLoop();
  }

  /** Reports a context the browser keeps suspended instead of looking stuck. */
  private watchSuspended(ctx: AudioContext): void {
    this.suspendedTimer = window.setTimeout(() => {
      this.suspendedTimer = null;
      if (this.cancelled || !this.listening) return;
      if (ctx.state !== 'running') {
        this.reportError(
          'The browser is not allowing audio capture to start (audio context is still suspended). Click the page, then press the mic button again.',
        );
      }
    }, 1500);
  }

  private reportError(e: unknown): void {
    if (this.errorReported || this.cancelled) return;
    this.errorReported = true;
    this.callbacks.onError(errMessage(e));
  }

  /**
   * Wires the stream into 4096-sample mono blocks. Uses an AudioWorklet (runs
   * on the audio thread, so UI work never drops audio) and falls back to a
   * ScriptProcessorNode where AudioWorklet is unavailable (tests, old browsers)
   * or fails to load. Either node's output is silence (we never write to it),
   * so nothing is played back through the speakers; the connection to
   * destination is what keeps the graph pulling audio.
   */
  private async attachTap(ctx: AudioContext, source: AudioNode): Promise<void> {
    if (
      ctx.audioWorklet &&
      typeof AudioWorkletNode !== 'undefined' &&
      typeof Blob !== 'undefined' &&
      typeof URL !== 'undefined' &&
      typeof URL.createObjectURL === 'function'
    ) {
      try {
        const url = URL.createObjectURL(new Blob([PCM_TAP_WORKLET], { type: 'application/javascript' }));
        try {
          // On a suspended context Firefox can leave addModule pending
          // forever; give up after a moment and use the ScriptProcessor.
          await Promise.race([
            ctx.audioWorklet.addModule(url),
            new Promise<void>((resolve) => window.setTimeout(resolve, 1500)),
          ]);
        } finally {
          URL.revokeObjectURL(url);
        }
        if (this.cancelled) return;
        const node = new AudioWorkletNode(ctx, 'pcm-tap', {
          numberOfInputs: 1,
          numberOfOutputs: 1,
          channelCount: 1,
          channelCountMode: 'explicit',
        });
        node.port.onmessage = (ev: MessageEvent) => {
          if (!this.listening) return;
          this.handleFrame(ev.data as Float32Array);
        };
        source.connect(node);
        node.connect(ctx.destination);
        this.workletNode = node;
        return;
      } catch {
        /* fall back to the ScriptProcessor below */
      }
    }
    if (this.cancelled) return;
    const processor = ctx.createScriptProcessor(4096, 1, 1);
    processor.onaudioprocess = (ev: AudioProcessingEvent) => {
      if (!this.listening) return;
      this.handleFrame(ev.inputBuffer.getChannelData(0));
    };
    source.connect(processor);
    processor.connect(ctx.destination);
    this.processor = processor;
  }

  /** Stops listening at once: abort any running request, drop its result (no task). */
  stop(): void {
    this.cancelled = true;
    this.listening = false;
    try {
      this.abortCtrl?.abort();
    } catch {
      /* already aborted */
    }
    this.abortCtrl = null;
    this.teardown();
  }

  /**
   * Stops listening and commits whatever was said since the last pause as an
   * utterance (used by the emulated-mic test when the audio file ends).
   */
  async flushAndStop(): Promise<void> {
    if (this.cancelled) return;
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
      const newAudioMs = (this.totalSamples - this.lastSentSamples) / SAMPLES_PER_MS;
      let text = this.interim;
      // Skip the last request when the previous transcription already covers
      // almost the whole utterance (each request costs a full whisper pass).
      const needRequest =
        this.lastSentSamples === 0 || newAudioMs >= MIN_FINAL_NEW_MS || !text.trim();
      if (needRequest && pcm.length >= MIN_WINDOW_MS * SAMPLES_PER_MS) {
        const fresh = await this.transcribe(pcm);
        if (fresh) text = fresh;
      }
      if (this.cancelled) return;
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
    this.pushPcm16k(pcm16k);
  }

  /** Speech gate + utterance buffer, shared by the microphone and file emulation. */
  private pushPcm16k(pcm16k: Float32Array) {
    // getChannelData returns a view the audio engine reuses: keep a copy.
    const copy = new Float32Array(pcm16k.length);
    copy.set(pcm16k);
    this.chunks.push(copy);
    this.totalSamples += copy.length;
    if (rms(copy) >= this.speechThreshold) {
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
    this.lastSentSamples = Math.max(0, this.lastSentSamples - n);
  }

  private resetUtterance() {
    this.chunks = [];
    this.totalSamples = 0;
    this.lastSpeechSample = 0;
    this.lastSentSamples = 0;
    this.speechDetected = false;
    this.interim = '';
  }

  private async transcribe(pcm: Float32Array): Promise<string> {
    const wav = encodeWavPcm16(pcm, TARGET_SAMPLE_RATE);
    const ctrl = new AbortController();
    this.abortCtrl = ctrl;
    try {
      return await transcribeWav({ apiBase: this.apiBase, token: this.token, wav, signal: ctrl.signal });
    } catch (e) {
      // An aborted request (stop pressed) is not an error.
      if (!this.cancelled && !ctrl.signal.aborted && !this.errorReported) {
        this.errorReported = true;
        this.callbacks.onError(errMessage(e));
      }
      return '';
    } finally {
      if (this.abortCtrl === ctrl) this.abortCtrl = null;
    }
  }

  private async runLoop(): Promise<void> {
    while (this.listening) {
      const started = performance.now();
      let didWork = false;
      try {
        didWork = await this.step();
      } catch (e) {
        if (!this.errorReported) {
          this.errorReported = true;
          this.callbacks.onError(errMessage(e));
        }
      }
      const elapsed = performance.now() - started;
      // While there is nothing to transcribe yet, poll quickly so the first
      // words of speech are sent as soon as a window exists (a full step
      // cadence is only worth waiting after a transcription ran).
      const cadence = didWork ? this.stepMs : Math.min(150, this.stepMs);
      await this.waitStep(elapsed, cadence);
    }
  }

  /** Waits out the rest of the step cadence, waking promptly when stopped. */
  private async waitStep(elapsedMs: number, cadenceMs: number = this.stepMs): Promise<void> {
    let remaining = cadenceMs - elapsedMs;
    while (remaining > 0 && this.listening) {
      const slice = Math.min(50, remaining);
      await sleep(slice);
      remaining -= slice;
    }
  }

  private async step(): Promise<boolean> {
    if (!this.listening || !this.speechDetected || this.totalSamples === 0) return false;
    const durationMs = this.totalSamples / SAMPLES_PER_MS;
    const silenceForMs = (this.totalSamples - this.lastSpeechSample) / SAMPLES_PER_MS;
    const finalize = silenceForMs >= this.silenceMs || durationMs >= this.maxUtteranceMs;
    const newAudioMs = (this.totalSamples - this.lastSentSamples) / SAMPLES_PER_MS;

    if (!finalize) {
      if (durationMs < MIN_WINDOW_MS) return false;
      // Every whisper request costs about the same (the model always encodes
      // a 30 s window), so re-transcribing the growing utterance on every
      // tick is wasteful — and when the CPU cannot keep up, it means
      // back-to-back inference. Only re-transcribe when enough new audio
      // arrived, waiting at least twice as long as the previous request took
      // (capped), so a slow model still leaves the CPU to the rest of the app.
      if (this.lastSentSamples > 0) {
        const intervalMs = Math.min(15000, Math.max(this.stepMs, this.lastInferenceMs * 2));
        if (newAudioMs < intervalMs) return false;
      }
    }

    // Snapshot before awaiting: audio keeps arriving while whisper runs.
    const pcm = this.snapshotPcm();
    if (pcm.length < MIN_WINDOW_MS * SAMPLES_PER_MS) return false;

    // At the end of an utterance the previous transcription may already cover
    // almost all of it — then no extra whisper pass is needed.
    const needRequest = finalize
      ? this.lastSentSamples === 0 || newAudioMs >= MIN_FINAL_NEW_MS || !this.interim.trim()
      : true;
    let text = '';
    if (needRequest) {
      const t0 = performance.now();
      text = await this.transcribe(pcm);
      this.lastInferenceMs = performance.now() - t0;
      this.lastSentSamples = pcm.length;
    }
    // stopped while the request was running: drop the result silently
    if (this.cancelled) return false;

    if (finalize) {
      const finalText = (text || this.interim).trim();
      // Only consume the audio that was transcribed; anything captured while
      // the request ran stays in the buffer for the next utterance.
      this.consumeSamples(pcm.length);
      this.lastSentSamples = 0;
      this.interim = '';
      if (this.totalSamples === 0) {
        this.resetUtterance();
      } else {
        // Audio arrived while the final request was running; keep its speech
        // marker so the next utterance is detected correctly.
        this.speechDetected = this.lastSpeechSample > 0;
      }
      if (finalText) this.callbacks.onUtterance(finalText);
      return true;
    }

    if (text && text !== this.interim) {
      this.interim = text;
      this.callbacks.onTranscript(text);
    }
    return true;
  }

  private teardown() {
    if (this.suspendedTimer !== null) {
      window.clearTimeout(this.suspendedTimer);
      this.suspendedTimer = null;
    }
    if (this.workletNode) {
      try {
        this.workletNode.port.onmessage = null;
        this.workletNode.disconnect();
      } catch {
        /* already disconnected */
      }
      this.workletNode = null;
    }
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
