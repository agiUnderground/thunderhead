import React, { useCallback, useEffect, useState } from 'react';
import { api, ProviderSettings, TelegramIntegration } from '../api';
import { loadUiState, saveUiState } from '../uiState';
import './SettingsView.css';

interface SettingsViewProps {
  authToken: string;
  userId: string;
}

type Section = 'integrations' | 'providers';
type IntegrationTab = 'telegram';

const SettingsView: React.FC<SettingsViewProps> = ({ authToken, userId }) => {
  const [section, setSection] = useState<Section>(() => loadUiState().settingsSection);
  const [integrationTab, setIntegrationTab] = useState<IntegrationTab>('telegram');

  // The open settings section survives a page refresh.
  useEffect(() => {
    saveUiState({ settingsSection: section });
  }, [section]);

  return (
    <div className="settings-view">
      <aside className="settings-view-nav" aria-label="Settings sections">
        <div className="settings-view-nav-title">Settings</div>
        <button
          type="button"
          className={`settings-view-nav-btn ${section === 'integrations' ? 'active' : ''}`}
          onClick={() => setSection('integrations')}
        >
          Integrations
        </button>
        {section === 'integrations' && (
          <div className="settings-view-subnav" role="tablist" aria-label="Integrations">
            <button
              type="button"
              role="tab"
              aria-selected={integrationTab === 'telegram'}
              className={`settings-view-subnav-btn ${integrationTab === 'telegram' ? 'active' : ''}`}
              onClick={() => setIntegrationTab('telegram')}
            >
              Telegram
            </button>
          </div>
        )}
        <button
          type="button"
          className={`settings-view-nav-btn ${section === 'providers' ? 'active' : ''}`}
          onClick={() => setSection('providers')}
        >
          LLM providers
        </button>
      </aside>

      <main className="settings-view-main">
        {section === 'integrations' && (
          <>
            <h2 className="settings-view-heading">Integrations</h2>
            <div className="settings-view-tabs" role="tablist">
              <button
                type="button"
                role="tab"
                aria-selected={integrationTab === 'telegram'}
                className={`settings-view-tab ${integrationTab === 'telegram' ? 'active' : ''}`}
                onClick={() => setIntegrationTab('telegram')}
              >
                Telegram
              </button>
            </div>
            {integrationTab === 'telegram' && <TelegramSettings authToken={authToken} userId={userId} />}
          </>
        )}
        {section === 'providers' && <ProvidersSettings authToken={authToken} />}
      </main>
    </div>
  );
};

// ---------------------------------------------------------------------------
// Integrations → Telegram
// ---------------------------------------------------------------------------

const TelegramSettings: React.FC<{ authToken: string; userId: string }> = ({ authToken, userId }) => {
  const [status, setStatus] = useState<TelegramIntegration | null>(null);
  const [token, setToken] = useState('');
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  // The owner Telegram id is private: shown masked, revealed by clicking it.
  const [showOwnerId, setShowOwnerId] = useState(false);

  const load = useCallback(async () => {
    try {
      setStatus(await api.telegramIntegration(authToken));
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, [authToken]);

  useEffect(() => {
    void load();
    // The bot starts/restarts a moment after a settings change: refresh a few
    // times while this tab is open so the status follows.
    const id = window.setInterval(() => void load(), 3000);
    return () => window.clearInterval(id);
  }, [load]);

  const saveToken = async () => {
    const t = token.trim();
    if (!t) {
      setError('Paste the access token BotFather gave you.');
      return;
    }
    setBusy(true);
    setMessage(null);
    setError(null);
    try {
      const next = await api.telegramUpdate(authToken, { token: t, userId });
      setStatus(next);
      setToken('');
      setMessage('Token saved (encrypted in config.json). The bot restarts with it.');
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const toggleGlobal = async () => {
    if (!status) return;
    setBusy(true);
    setError(null);
    setMessage(null);
    try {
      const next = await api.telegramUpdate(authToken, { enabled: !status.enabled });
      setStatus(next);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const clearToken = async () => {
    setBusy(true);
    setError(null);
    setMessage(null);
    try {
      const next = await api.telegramUpdate(authToken, { token: '', enabled: false });
      setStatus(next);
      setMessage('Token removed; the bot is stopped.');
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="settings-view-panel" data-testid="settings-telegram">
      <h3 className="settings-view-subheading">Telegram bot</h3>
      <p className="settings-view-hint">
        A private bot to talk to Thunderhead from Telegram: browse workspaces and their sessions, send tasks and
        check their status, screenshots on demand, the inventory (including disposable containers) and the
        concept space. Only your Telegram account is allowed to use it.
      </p>

      <h4 className="settings-view-step-title">Create the bot with @BotFather</h4>
      <ol className="settings-view-steps">
        <li>
          Open Telegram and start a chat with <code>@BotFather</code>.
        </li>
        <li>
          Send <code>/newbot</code> and follow the prompts: a display name, then a username ending in{' '}
          <code>bot</code>.
        </li>
        <li>
          BotFather answers with the bot&apos;s <strong>access token</strong> (it looks like{' '}
          <code>123456789:AA…</code>). Copy it.
        </li>
        <li>
          Paste the token below and press <strong>Save token</strong>. It is stored encrypted in{' '}
          <code>~/.config/thunderhead/config.json</code>.
        </li>
        <li>
          After it is enabled, send <code>/start</code> to your bot from your own Telegram account to bind it as
          the owner.
        </li>
      </ol>

      <div className="settings-view-form-row">
        <input
          type="password"
          className="settings-view-input"
          placeholder={status?.tokenSet ? `Token set (${status.tokenHint || 'hidden'}) — paste a new one to replace` : '123456789:AA…'}
          value={token}
          onChange={e => setToken(e.target.value)}
          autoComplete="off"
          spellCheck={false}
        />
        <button type="button" className="settings-view-btn primary" disabled={busy} onClick={() => void saveToken()}>
          Save token
        </button>
        {status?.tokenSet && (
          <button type="button" className="settings-view-btn" disabled={busy} onClick={() => void clearToken()}>
            Remove
          </button>
        )}
      </div>

      {message && <div className="settings-view-message ok">{message}</div>}
      {error && <div className="settings-view-message error">{error}</div>}

      {status && (
        <div className="settings-view-status">
          <div className="settings-view-status-row">
            <span>Configured</span>
            <span className={status.configured ? 'ok' : 'off'}>{status.configured ? 'yes' : 'no'}</span>
          </div>
          <div className="settings-view-status-row">
            <span>Running</span>
            <span className={status.running ? 'ok' : 'off'}>{status.running ? 'yes' : 'no'}</span>
          </div>
          <div className="settings-view-status-row">
            <span>Bot</span>
            <span>{status.username ? `@${status.username}` : '—'}</span>
          </div>
          <div className="settings-view-status-row">
            <span>Owner Telegram id</span>
            {status.ownerId != null ? (
              <span
                className="settings-view-reveal"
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
              <span>not bound yet (send /start to the bot)</span>
            )}
          </div>
          <div className="settings-view-status-row">
            <span>Acts as Thunderhead account</span>
            <span>{status.userId ? status.userId : 'first registered user'}</span>
          </div>
          {status.tokenFromEnv && (
            <div className="settings-view-status-row">
              <span>Token source</span>
              <span>environment (TELEGRAM_BOT_TOKEN) — it wins over config.json</span>
            </div>
          )}
        </div>
      )}

      {status?.tokenSet && (
        <div className="settings-view-enable">
          <button
            type="button"
            className={`settings-view-btn ${status.enabled ? '' : 'primary'}`}
            disabled={busy}
            onClick={() => void toggleGlobal()}
          >
            {status.enabled ? 'Turn off globally' : 'Turn on globally'}
          </button>
          {status.enabled ? (
            <p className="settings-view-hint">
              <strong>Enabled globally.</strong> New sessions — disposable containers included — receive this token
              in their config. The bot runs on this backend.
            </p>
          ) : (
            <p className="settings-view-hint">
              <strong>Not enabled.</strong> You can also turn Telegram on for a single session instead: open that
              session&apos;s <strong>Settings → Integrations → Telegram</strong> and enable it there.
            </p>
          )}
        </div>
      )}
    </section>
  );
};

// ---------------------------------------------------------------------------
// LLM providers
// ---------------------------------------------------------------------------

const ProvidersSettings: React.FC<{ authToken: string }> = ({ authToken }) => {
  const [data, setData] = useState<ProviderSettings | null>(null);
  const [keys, setKeys] = useState<Record<string, string>>({});
  const [urls, setUrls] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [defProvider, setDefProvider] = useState('');
  const [defModel, setDefModel] = useState('');
  /** Provider whose API key is waiting for the delete confirmation. */
  const [removeId, setRemoveId] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const next = await api.providerSettings(authToken);
      setData(next);
      setDefProvider(next.defaultProvider);
      setDefModel(next.defaultModel);
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, [authToken]);

  useEffect(() => {
    void load();
  }, [load]);

  // Escape closes the remove-key confirmation.
  useEffect(() => {
    if (!removeId) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && busy === null) setRemoveId(null);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [removeId, busy]);

  /** Deletes a provider's API key (sends an empty apiKey; confirmed first). */
  const removeKey = async (id: string) => {
    setBusy(id);
    setMessage(null);
    setError(null);
    try {
      const next = await api.saveProviderSettings(authToken, { provider: id, apiKey: '' });
      setData(next);
      setDefProvider(next.defaultProvider);
      setDefModel(next.defaultModel);
      setKeys(prev => ({ ...prev, [id]: '' }));
      const name = next.providers.find(p => p.id === id)?.name ?? id;
      setMessage(`Removed the API key for ${name}.`);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(null);
      setRemoveId(null);
    }
  };

  const pendingRemove = removeId ? data?.providers.find(p => p.id === removeId) : undefined;

  const saveKey = async (id: string) => {
    setBusy(id);
    setMessage(null);
    setError(null);
    try {
      const payload: { provider: string; apiKey?: string; baseUrl?: string } = { provider: id };
      if (keys[id] !== undefined) payload.apiKey = keys[id].trim();
      if (urls[id] !== undefined) payload.baseUrl = urls[id].trim();
      const next = await api.saveProviderSettings(authToken, payload);
      setData(next);
      setDefProvider(next.defaultProvider);
      setDefModel(next.defaultModel);
      setKeys(prev => ({ ...prev, [id]: '' }));
      setMessage(`Saved ${id}.`);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(null);
    }
  };

  const saveDefault = async () => {
    setBusy('__default__');
    setMessage(null);
    setError(null);
    try {
      const next = await api.saveProviderSettings(authToken, {
        defaultProvider: defProvider,
        defaultModel: defModel,
      });
      setData(next);
      setMessage(`Default model: ${next.defaultProvider} / ${next.defaultModel}.`);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(null);
    }
  };

  const selected = data?.providers.find(p => p.id === defProvider);

  return (
    <section className="settings-view-panel" data-testid="settings-providers">
      <h3 className="settings-view-subheading">LLM providers</h3>
      <p className="settings-view-hint">
        API keys for the language-model providers. They are saved encrypted in{' '}
        <code>~/.config/thunderhead/config.json</code>; a key is never shown again — only its last four
        characters. <strong>Remove key</strong> deletes a key from the config (you are asked to confirm).
      </p>
      {data?.configLocked && (
        <div className="settings-view-message error">
          config.json is encrypted and locked — sign out and sign in again to unlock it.
        </div>
      )}
      {message && <div className="settings-view-message ok">{message}</div>}
      {error && <div className="settings-view-message error">{error}</div>}

      {data && (
        <>
          <div className="settings-view-default-row">
            <label className="settings-view-field">
              <span>Default provider</span>
              <select
                value={defProvider}
                onChange={e => {
                  const id = e.target.value;
                  setDefProvider(id);
                  const p = data.providers.find(x => x.id === id);
                  if (p) setDefModel(p.defaultModel);
                }}
              >
                {data.providers.map(p => (
                  <option key={p.id} value={p.id}>
                    {p.name} {p.hasKey ? '✓' : ''}
                  </option>
                ))}
              </select>
            </label>
            <label className="settings-view-field">
              <span>Default model</span>
              <input
                list="provider-models"
                value={defModel}
                onChange={e => setDefModel(e.target.value)}
              />
              <datalist id="provider-models">
                {(selected?.models ?? []).map(m => (
                  <option key={m} value={m} />
                ))}
              </datalist>
            </label>
            <button
              type="button"
              className="settings-view-btn primary"
              disabled={busy !== null}
              onClick={() => void saveDefault()}
            >
              Save default
            </button>
          </div>

          <div className="settings-view-providers">
            {data.providers.map(p => (
              <div key={p.id} className="settings-view-provider">
                <div className="settings-view-provider-head">
                  <span className="settings-view-provider-name">{p.name}</span>
                  {data.defaultProvider === p.id && <span className="settings-view-tag">default</span>}
                  <span className={`settings-view-tag ${p.hasKey ? 'ok' : 'off'}`}>
                    {p.hasKey ? `key set ${p.keyHint}` : 'no key'}
                  </span>
                </div>
                <div className="settings-view-form-row">
                  <input
                    type="password"
                    className="settings-view-input"
                    placeholder={p.hasKey ? 'Paste a new API key to replace' : 'API key'}
                    value={keys[p.id] ?? ''}
                    onChange={e => setKeys(prev => ({ ...prev, [p.id]: e.target.value }))}
                    autoComplete="off"
                    spellCheck={false}
                  />
                  <input
                    type="text"
                    className="settings-view-input"
                    placeholder={p.baseUrl || 'base URL'}
                    value={urls[p.id] ?? ''}
                    onChange={e => setUrls(prev => ({ ...prev, [p.id]: e.target.value }))}
                    autoComplete="off"
                    spellCheck={false}
                  />
                  <button
                    type="button"
                    className="settings-view-btn"
                    disabled={busy !== null || ((keys[p.id] ?? '') === '' && (urls[p.id] ?? '') === '')}
                    onClick={() => void saveKey(p.id)}
                  >
                    {busy === p.id ? 'Saving…' : 'Save'}
                  </button>
                  {p.hasKey && (
                    <button
                      type="button"
                      className="settings-view-btn danger"
                      disabled={busy !== null}
                      data-testid={`remove-key-${p.id}`}
                      onClick={() => setRemoveId(p.id)}
                    >
                      Remove key
                    </button>
                  )}
                </div>
              </div>
            ))}
          </div>
        </>
      )}

      {removeId && (
        <div
          className="shell-modal-backdrop"
          onClick={() => {
            if (busy === null) setRemoveId(null);
          }}
        >
          <div
            className="shell-modal"
            role="dialog"
            aria-modal="true"
            aria-labelledby="remove-key-dialog-title"
            onClick={e => e.stopPropagation()}
          >
            <div className="shell-modal-title" id="remove-key-dialog-title">
              Remove API key
            </div>
            <p className="shell-modal-body">
              Remove the API key for <strong>{pendingRemove?.name ?? removeId}</strong>? The key is
              deleted from <code>config.json</code> and cannot be recovered — you will have to paste a
              new key to use this provider again.
            </p>
            <div className="shell-modal-actions">
              <button
                type="button"
                className="shell-modal-cancel"
                disabled={busy !== null}
                onClick={() => setRemoveId(null)}
                autoFocus
              >
                Cancel
              </button>
              <button
                type="button"
                className="shell-modal-danger"
                disabled={busy !== null}
                data-testid="confirm-remove-key"
                onClick={() => void removeKey(removeId)}
              >
                {busy === removeId ? 'Removing…' : 'Remove key'}
              </button>
            </div>
          </div>
        </div>
      )}
    </section>
  );
};

export default SettingsView;
