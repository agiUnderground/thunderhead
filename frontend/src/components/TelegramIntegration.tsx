import React, { useCallback, useEffect, useState } from 'react';
import { api, TelegramIntegration as TelegramIntegrationStatus, getStoredToken } from '../api';
import './TelegramIntegration.css';

interface TelegramIntegrationProps {
  /** True while the Integrations tab is the one visible (refreshes on open). */
  active: boolean;
}

const TelegramIntegration: React.FC<TelegramIntegrationProps> = ({ active }) => {
  const [status, setStatus] = useState<TelegramIntegrationStatus | null>(null);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      const next = await api.telegramIntegration(getStoredToken());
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

  return (
    <div className="telegram-integration">
      <div className="telegram-section-title">Telegram bot</div>
      <p className="telegram-hint">
        A private bot to talk to Thunderhead from Telegram: browse workspaces and their sessions, send tasks
        and check their status, screenshots on demand, the inventory (including disposable containers) and
        the concept space. Only your Telegram account is allowed to use it.
      </p>

      {error && <div className="telegram-error">{error}</div>}

      {status ? (
        <div className="telegram-status" data-testid="telegram-status">
          <div className="telegram-status-row">
            <span className="telegram-label">Configured</span>
            <span className={`telegram-value ${status.configured ? 'ok' : 'off'}`}>
              {status.configured ? 'yes' : 'no'}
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
            <span className="telegram-value">
              {status.ownerId !== null && status.ownerId !== undefined ? String(status.ownerId) : 'not bound yet'}
            </span>
          </div>
        </div>
      ) : (
        !error && <div className="telegram-hint">Checking Telegram status…</div>
      )}

      <p className="telegram-hint">
        To enable it, create a bot with <code>@BotFather</code> and set <code>telegram.token</code> in{' '}
        <code>config.json</code> (or the <code>TELEGRAM_BOT_TOKEN</code> environment variable), then restart
        the backend. Leave <code>telegram.allowedUserIds</code> empty and send <code>/start</code> to the bot
        to bind your account as its owner, or list your Telegram user ids there.
      </p>
    </div>
  );
};

export default TelegramIntegration;
