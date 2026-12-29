import React, { useCallback, useEffect, useRef, useState } from 'react';
import { api, WhisperStatus, getStoredToken } from '../api';
import {
  startVoiceTest,
  stopVoiceTest,
  subscribeVoiceTestState,
  VoiceTestState,
} from '../voiceBridge';
import './VoiceSettings.css';

interface VoiceSettingsProps {
  /** True while the Voice tab is the one visible (refreshes status on open). */
  active: boolean;
}

/** Bytes as a human-readable size (MB below 1 GB, GB above). */
function formatModelSize(bytes: number): string {
  if (bytes >= 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024 * 1024)).toFixed(1)} GB`;
  if (bytes >= 1024 * 1024) return `${Math.round(bytes / (1024 * 1024))} MB`;
  return `${Math.round(bytes / 1024)} KB`;
}

/** Seconds as m:ss. */
function formatTime(sec: number): string {
  const s = Math.max(0, Math.round(sec));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

const VoiceSettings: React.FC<VoiceSettingsProps> = ({ active }) => {
  const [status, setStatus] = useState<WhisperStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [testState, setTestState] = useState<VoiceTestState>({
    running: false,
    name: null,
    elapsedSec: 0,
    durationSec: 0,
    interim: '',
    committed: '',
  });
  const pollRef = useRef<number | null>(null);

  const refresh = useCallback(async () => {
    try {
      const next = await api.whisperStatus(getStoredToken());
      setStatus(next);
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, []);

  // Load on mount and refresh whenever the tab becomes visible.
  useEffect(() => {
    if (!active) return;
    void refresh();
  }, [active, refresh]);

  // Poll while any download is running so the progress bar advances.
  useEffect(() => {
    if (!active) return;
    const downloading = !!status?.models.some((m) => m.downloading);
    if (!downloading) return;
    pollRef.current = window.setTimeout(() => {
      void refresh();
    }, 600);
    return () => {
      if (pollRef.current !== null) {
        window.clearTimeout(pollRef.current);
        pollRef.current = null;
      }
    };
  }, [active, status, refresh]);

  useEffect(() => subscribeVoiceTestState(setTestState), []);

  const run = async (id: string, fn: () => Promise<WhisperStatus>) => {
    setBusy(id);
    try {
      const next = await fn();
      setStatus(next);
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(null);
    }
  };

  const onPickTestFile = (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = '';
    if (!file) return;
    if (!startVoiceTest(file)) {
      setError('The chat field is not ready for a voice test.');
    }
  };

  return (
    <div className="voice-settings">
      <div className="voice-section-title">Whisper voice input (CPU · English only)</div>
      <p className="voice-hint">
        The microphone button transcribes locally with <code>whisper.cpp</code>: CPU only, English only.
        Speed depends on the model — <strong>tiny.en</strong> is fastest, <strong>base.en</strong> (default) is
        the best balance for live speech, <strong>small.en</strong> and <strong>medium.en</strong> are more
        accurate but slower than real time on a CPU. Models are several hundred MB — download the one you want first.
      </p>

      {status && !status.engineReady && (
        <div className="voice-warning">
          whisper-server is not installed in this backend build. Rebuild the backend image to enable voice
          input.
        </div>
      )}
      {error && <div className="voice-error">{error}</div>}

      <div className="voice-models">
        {(status?.models ?? []).map((m) => {
          const selected = status?.selected === m.id;
          const percent = Math.round(Math.max(0, Math.min(1, m.progress)) * 100);
          return (
            <div key={m.id} className={`voice-model-row ${selected ? 'selected' : ''}`}>
              <label className="voice-model-radio">
                <input
                  type="radio"
                  name="whisper-model"
                  checked={selected}
                  disabled={busy !== null}
                  onChange={() => {
                    if (!selected) void run(m.id, () => api.whisperSelect(getStoredToken(), m.id));
                  }}
                />
                <span className="voice-model-name">{m.name}</span>
              </label>
              <span className="voice-model-size">{formatModelSize(m.sizeBytes)}</span>

              <div className="voice-model-status">
                {m.downloading ? (
                  <>
                    <span className="voice-progress-text">
                      {percent}% · {formatModelSize(m.downloadedBytes)} / {formatModelSize(m.sizeBytes)}
                    </span>
                    <span className="voice-progress-bar">
                      <span className="voice-progress-fill" style={{ width: `${percent}%` }} />
                    </span>
                    <button
                      type="button"
                      className="voice-btn"
                      onClick={() => void run(m.id, () => api.whisperCancelDownload(getStoredToken(), m.id))}
                    >
                      Cancel
                    </button>
                  </>
                ) : m.downloaded ? (
                  <>
                    <span className="voice-downloaded">Downloaded</span>
                    {selected && <span className="voice-selected-tag">in use</span>}
                    <button
                      type="button"
                      className="voice-btn danger"
                      disabled={busy !== null || selected}
                      title={selected ? 'This model is in use — select another model before deleting it' : 'Remove the downloaded model file'}
                      onClick={() => void run(m.id, () => api.whisperDelete(getStoredToken(), m.id))}
                    >
                      Delete
                    </button>
                  </>
                ) : (
                  <>
                    {m.error && <span className="voice-error-inline" title={m.error}>failed</span>}
                    <button
                      type="button"
                      className="voice-btn primary"
                      disabled={busy !== null}
                      onClick={() => void run(m.id, () => api.whisperDownload(getStoredToken(), m.id))}
                    >
                      Download
                    </button>
                  </>
                )}
              </div>
            </div>
          );
        })}
        {!status && !error && <div className="voice-hint">Loading models…</div>}
      </div>

      {status && (
        <p className="voice-hint">
          Selected: <strong>{status.models.find((m) => m.id === status.selected)?.name ?? status.selected}</strong>
          {status.models.find((m) => m.id === status.selected)?.downloaded
            ? ' — ready.'
            : ' — not downloaded yet; voice input needs a downloaded model.'}
        </p>
      )}

      <div className="voice-test">
        <div className="voice-section-title">Emulate a microphone (test with an audio file)</div>
        <p className="voice-hint">
          Feeds a WAV/MP3/M4A file into the same pipeline as the microphone at real-time pace — the interim
          transcript appears in the chat field and every finished sentence becomes a task. The file is
          decoded in the browser and sent straight to Whisper (CPU), so it works in every browser without
          an audio device; the first words show up a few seconds in (longer with small.en or medium.en).
          A short clip of clear English works best.
        </p>
        <div className="voice-test-row">
          {/* A <label for> opens the native picker itself — no programmatic
              input.click(), which Firefox ignores across an await or on a
              display:none input. The input stays rendered but visually hidden. */}
          <input
            id="voice-test-file"
            type="file"
            accept="audio/*"
            className="voice-file-input"
            onChange={onPickTestFile}
            data-testid="voice-test-file"
          />
          <label htmlFor="voice-test-file" className="voice-btn voice-file-label">
            Choose audio file…
          </label>
          {testState.running ? (
            <>
              <span className="voice-test-running">
                ▶ {testState.name} · {formatTime(testState.elapsedSec)}
                {testState.durationSec > 0 ? ` / ${formatTime(testState.durationSec)}` : ''}
              </span>
              <button type="button" className="voice-btn danger" onClick={() => stopVoiceTest()}>
                Stop test
              </button>
            </>
          ) : (
            <span className="voice-test-idle">No test running</span>
          )}
        </div>
        {testState.running && (
          <div className="voice-test-feedback">
            {testState.interim ? (
              <span className="voice-test-interim">“{testState.interim}”</span>
            ) : (
              <span className="voice-test-waiting">listening for speech… (first words appear in the chat field)</span>
            )}
            {testState.committed && (
              <span className="voice-test-committed">✓ sent as a task: “{testState.committed}”</span>
            )}
          </div>
        )}
        {!testState.running && testState.committed && (
          <div className="voice-test-feedback">
            <span className="voice-test-committed">✓ last test: sent as a task: “{testState.committed}”</span>
          </div>
        )}
      </div>
    </div>
  );
};

export default VoiceSettings;
