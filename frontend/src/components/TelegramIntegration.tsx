import React, { useCallback, useEffect, useState } from 'react';
import { CONFIG } from '../config';
import { api, TelegramIntegration as TelegramIntegrationStatus, getStoredToken } from '../api';
import './TelegramIntegration.css';

interface TelegramIntegrationProps {
  /** True while the Integrations tab is the one visible (refreshes on open). */
  active: boolean;
  /** The session's backend (IP); empty → the main backend. */
  targetHost?: string | null;
}

const TelegramIntegration: React.FC<TelegramIntegrationProps> = ({ active, targetHost }) => {
  const [status, setStatus] = useState<TelegramIntegrationStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // The owner Telegram id is private: shown masked, revealed by clicking it.
  const [showOwnerId, setShowOwnerId] = useState(false);

  // The session's own backend when it answers with our login; the main
  // backend otherwise (a disposable/remote backend has its own accounts).
  const host = targetHost && targetHost.trim() ? CONFIG.getHttpUrl(targetHost, '') : CONFIG.BACKEND_URL;
  const onMain = host === CONFIG.BACKEND_URL;

  const call = useCallback(
    async (method: 'GET' | 'POST', body?: unknown): Promise<TelegramIntegrationStatus> => {
      const token = getStoredToken();
      const res = await fetch(`${host}/api/integrations/telegram`, {
        method,
        headers: {
          'Content-Type': 'application/json',
          ...(token ? { Authorization: `Bearer ${token}` } : {}),
        },
        body: body === undefined ? undefined : JSON.stringify(body),
      });
      if (!res.ok) {
        const text = await res.text().catch(() => res.statusText);
        throw new Error(text || `HTTP ${res.status}`);
      }
      return (await res.json()) as TelegramIntegrationStatus;
    },
    [host],
  );

  const refresh = useCallback(async () => {
    try {
      setStatus(await call('GET'));
      setError(null);
    } catch (e) {
      if (!onMain) {
        // This session's backend does not accept our login (its own DB):
        // show the main backend's status and explain the global toggle.
        try {
          setStatus(await api.telegramIntegration(getStoredToken()));
          setNote(
            'This session runs its own backend with its own accounts, so its Telegram setting cannot be changed from here — use Settings → Integrations → Telegram to configure it globally (new sessions, disposable containers included, get the token).',
          );
          setError(null);
          return;
        } catch {
          /* fall through to the error */
        }
      }
      setError(e instanceof Error ? e.message : String(e));
    }
  }, [call, onMain]);

  useEffect(() => {
    if (!active) return;
    void refresh();
  }, [active, refresh]);

  const toggle = async () => {
    if (!status) return;
    setBusy(true);
    setError(null);
    setNote(null);
    try {
      setStatus(await call('POST', { enabled: !status.enabled }));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="telegram-integration">
      <div className="telegram-section-title">Telegram bot</div>
      <p className="telegram-hint">
        A private bot to talk to Thunderhead from Telegram: browse workspaces and their sessions, send tasks
        and check their status, screenshots on demand, the inventory (including disposable containers) and
        the concept space. Only your Telegram account is allowed to use it.
      </p>

      {error && <div className="telegram-error">{error}</div>}
      {note && <div className="telegram-hint">{note}</div>}

      {status ? (
        <div className="telegram-status" data-testid="telegram-status">
          <div className="telegram-status-row">
            <span className="telegram-label">Configured</span>
            <span className={`telegram-value ${status.configured ? 'ok' : 'off'}`}>
              {status.configured ? 'yes' : 'no'}
            </span>
          </div>
          <div className="telegram-status-row">
            <span className="telegram-label">Enabled</span>
            <span className={`telegram-value ${status.enabled ? 'ok' : 'off'}`}>
              {status.enabled ? 'yes' : 'no'}
            </span>
          </div>
          <div className="telegram-status-row">
            <span className="telegram-label">Running</span>
            <span className={`telegram-value ${status.running ? 'ok' : 'off'}`}>
              {status.running ? 'yes' : 'no'}
            </span>
          </div>
          <div className="telegram-status-row">
            <span className="telegram-label">Bot</span>
            <span className="telegram-value">{status.username ? `@${status.username}` : '—'}</span>
          </div>
          <div className="telegram-status-row">
            <span className="telegram-label">Owner id</span>
            {status.ownerId !== null && status.ownerId !== undefined ? (
              <span
                className="telegram-value telegram-reveal"
                role="button"
                tabIndex={0}
                title={showOwnerId ? 'Click to hide' : 'Click to reveal'}
                onClick={() => setShowOwnerId(v => !v)}
                onKeyDown={e => {
                  if (e.key === 'Enter' || e.key === ' ') {
                    e.preventDefault();
                    setShowOwnerId(v => !v);
                  }
                }}
              >
                {showOwnerId ? String(status.ownerId) : '************'}
              </span>
            ) : (
              <span className="telegram-value">not bound yet</span>
            )}
          </div>
        </div>
      ) : (
        !error && <div className="telegram-hint">Checking Telegram status…</div>
      )}

      {status && !note && (
        <div className="telegram-actions">
          <button type="button" className="dbg-btn" disabled={busy || !status.tokenSet} onClick={() => void toggle()}>
            {status.enabled ? 'Turn off for this session' : 'Turn on for this session'}
          </button>
        </div>
      )}

      <p className="telegram-hint">
        Configure the bot token once in <strong>Settings → Integrations → Telegram</strong> (create the bot with{' '}
        <code>@BotFather</code>). Enabled globally, the token is added to every new session — disposable
        containers included. For individual control, turn it on here per session. Send <code>/start</code> to
        the bot from your Telegram account to bind it as the owner.
      </p>
    </div>
  );
};

export default TelegramIntegration;
