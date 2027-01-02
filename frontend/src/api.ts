import { CONFIG } from './config';

export interface AuthUser {
  id: string;
  username: string;
  activeWorkspaceId?: string;
  /** "<provider>/<model id>" keys starred in the model picker (listed first). */
  starredModels?: string[];
  createdAt?: number;
}

export interface AuthData {
  token: string;
  expiresAt: number;
  user: AuthUser;
}

export interface PersistedSession {
  id: string;
  ip: string;
  name: string;
  selected: boolean;
  maximized: boolean;
}

export interface PersistedTask {
  id: string;
  sessionId?: string;
  sessionIp?: string;
  status: string;
  message: string;
  /** What created the task: "web" (the UI) or an integration id ("telegram"). */
  source?: string;
  model?: string;
  thinkingLevel?: string;
  executionEngine?: string;
  executionEngineVersion?: string;
  sequenceNumber?: number;
  createdAt?: number;
  completedAt?: number;
  /** The user's verdict of the finished task (thumbs on its card). */
  feedback?: 'approved' | 'rejected';
}

export interface WorkspaceSelection {
  model?: { modelId: string; provider: string; thinkingLevel: string } | null;
  engine?: { name: string; version: string } | null;
}

export interface ExecutionEngineOption {
  name: string;
  version: string;
  description?: string;
  isDefault?: boolean;
}

export interface WorkspaceData {
  id: string;
  name: string;
  isDefault: boolean;
  fps?: number;
  tokenUsage?: number;
  networkUsage?: number;
  createdAt: number;
  updatedAt: number;
  sessions: PersistedSession[];
  tasks: PersistedTask[];
  selection?: WorkspaceSelection;
}

export interface InventoryServer {
  id: string;
  name: string;
  ip: string;
  description: string;
  createdAt: number;
  updatedAt: number;
  /** Row backed by a temporary Docker container (see createDisposableContainer). */
  isDisposable?: boolean;
  desktop?: string;
  /** Docker container id of a disposable row; destroyed with the row. */
  containerId?: string;
}

/** Status of the private Telegram bot integration (Settings → Integrations). */
export interface TelegramIntegration {
  configured: boolean;
  enabled: boolean;
  running: boolean;
  username: string;
  ownerId: number | null;
  /** Thunderhead account the bot acts as (empty = the first registered user). */
  userId?: string;
  tokenSet?: boolean;
  /** Last four characters of the token (never the token itself). */
  tokenHint?: string;
  tokenFromEnv?: boolean;
}

/** One LLM provider in the Settings → LLM providers list (never the key). */
export interface ProviderSettingsEntry {
  id: string;
  name: string;
  baseUrl: string;
  hasKey: boolean;
  keyHint: string;
  models: string[];
  defaultModel: string;
}

export interface ProviderSettings {
  defaultProvider: string;
  defaultModel: string;
  configLocked: boolean;
  providers: ProviderSettingsEntry[];
}

export interface Capabilities {
  disposableContainers: boolean;
  disposableContainersReason?: string;
}

export interface WhisperModelStatus {
  id: string;
  name: string;
  sizeBytes: number;
  downloaded: boolean;
  downloadedBytes: number;
  downloading: boolean;
  /** 0..1 while downloading. */
  progress: number;
  error?: string;
}

export interface WhisperStatus {
  models: WhisperModelStatus[];
  /** Model id currently used for voice input (e.g. "small.en"). */
  selected: string;
  /** Whether the backend ships the whisper-server engine binary. */
  engineReady: boolean;
  enginePath?: string;
}

export interface RecordingInfo {
  name: string;
  path: string;
  size: number;
  startedAt: string;
  updatedAt: string;
}

export interface RecordingUpload {
  sessionId: string;
  sessionIp: string;
  /** Epoch milliseconds when the recording started. */
  startedAt: number;
  blob: Blob;
  /** When true, appends the blob as an incremental chunk to the file. */
  append?: boolean;
  /** Existing recording filename returned by the first append chunk. */
  name?: string;
}

const AUTH_STORAGE_KEY = 'ua_auth';

export function loadStoredAuth(): AuthData | null {
  try {
    const raw = localStorage.getItem(AUTH_STORAGE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as AuthData;
    if (!parsed?.token || !parsed?.expiresAt || !parsed?.user) return null;
    if (Date.now() >= parsed.expiresAt) {
      localStorage.removeItem(AUTH_STORAGE_KEY);
      return null;
    }
    return parsed;
  } catch {
    return null;
  }
}

export function saveStoredAuth(auth: AuthData): void {
  localStorage.setItem(AUTH_STORAGE_KEY, JSON.stringify(auth));
}

export function clearStoredAuth(): void {
  localStorage.removeItem(AUTH_STORAGE_KEY);
}

/** Token of the signed-in user, for helpers outside the React tree. */
export function getStoredToken(): string {
  return loadStoredAuth()?.token ?? '';
}

async function apiFetch<T>(path: string, token: string, init: RequestInit = {}): Promise<T> {
  const headers: Record<string, string> = {
    'Content-Type': 'application/json',
    ...(init.headers as Record<string, string> | undefined),
  };
  if (token) {
    headers['Authorization'] = `Bearer ${token}`;
  }

  const res = await fetch(`${CONFIG.BACKEND_URL}${path}`, {
    ...init,
    credentials: 'include',
    headers,
  });

  if (!res.ok) {
    const text = await res.text().catch(() => res.statusText);
    let msg = text;
    try {
      const parsed = JSON.parse(text);
      if (parsed?.error) msg = parsed.error;
    } catch {
      // plain text error
    }
    const err = new Error(msg || `HTTP ${res.status}`) as Error & { status?: number };
    err.status = res.status;
    throw err;
  }

  return res.json() as Promise<T>;
}

export const api = {
  me(token: string) {
    return apiFetch<{ user: AuthUser; expiresAt: number }>('/api/auth/me', token, { method: 'GET' });
  },
  logout(token: string) {
    return apiFetch<{ result: string }>('/api/auth/logout', token, { method: 'POST' });
  },
  listWorkspaces(token: string) {
    return apiFetch<{ workspaces: WorkspaceData[] }>('/api/workspaces', token, { method: 'GET' });
  },
  createWorkspace(token: string, name: string) {
    return apiFetch<WorkspaceData>('/api/workspaces', token, {
      method: 'POST',
      body: JSON.stringify({ name }),
    });
  },
  renameWorkspace(token: string, id: string, name: string) {
    return apiFetch<{ result: string }>(`/api/workspaces/${encodeURIComponent(id)}`, token, {
      method: 'PATCH',
      body: JSON.stringify({ name }),
    });
  },
  deleteWorkspace(token: string, id: string) {
    return apiFetch<{ result: string }>(`/api/workspaces/${encodeURIComponent(id)}`, token, {
      method: 'DELETE',
    });
  },
  setWorkspaceSelection(token: string, id: string, selection: WorkspaceSelection) {
    return apiFetch<{ result: string }>(`/api/workspaces/${encodeURIComponent(id)}/selection`, token, {
      method: 'PUT',
      body: JSON.stringify(selection),
    });
  },
  setActiveWorkspace(token: string, activeWorkspaceId: string) {
    return apiFetch<{ result: string }>('/api/user/preferences', token, {
      method: 'PUT',
      body: JSON.stringify({ activeWorkspaceId }),
    });
  },
  setStarredModels(token: string, starredModels: string[]) {
    return apiFetch<{ result: string; starredModels?: string[] }>('/api/user/preferences', token, {
      method: 'PUT',
      body: JSON.stringify({ starredModels }),
    });
  },
  saveWorkspaceState(
    token: string,
    id: string,
    payload: {
      sessions: PersistedSession[];
      tasks: PersistedTask[];
      fps: number;
      tokenUsage: number;
      networkUsage: number;
    }
  ) {
    return apiFetch<{ result: string }>(`/api/workspaces/${encodeURIComponent(id)}/state`, token, {
      method: 'PUT',
      body: JSON.stringify(payload),
    });
  },
  listInventory(token: string) {
    return apiFetch<{ servers: InventoryServer[] }>('/api/inventory', token, { method: 'GET' });
  },
  createInventoryServer(token: string, payload: { name: string; ip: string; description: string }) {
    return apiFetch<InventoryServer>('/api/inventory', token, {
      method: 'POST',
      body: JSON.stringify(payload),
    });
  },
  updateInventoryServer(token: string, id: string, payload: { name: string; ip: string; description: string }) {
    return apiFetch<InventoryServer>(`/api/inventory/${encodeURIComponent(id)}`, token, {
      method: 'PATCH',
      body: JSON.stringify(payload),
    });
  },
  deleteInventoryServer(token: string, id: string) {
    return apiFetch<{ result: string }>(`/api/inventory/${encodeURIComponent(id)}`, token, {
      method: 'DELETE',
    });
  },
  /** Which optional features this deployment supports. */
  getCapabilities(token: string) {
    return apiFetch<Capabilities>('/api/capabilities', token, { method: 'GET' });
  },
  /** Status of the private Telegram bot integration. */
  telegramIntegration(token: string) {
    return apiFetch<TelegramIntegration>('/api/integrations/telegram', token, { method: 'GET' });
  },
  /**
   * Saves the Telegram integration settings: `token` (stored encrypted in
   * config.json), `enabled` (turn the bot on/off), `userId` (the Thunderhead
   * account the bot acts as). The bot restarts with the new settings.
   */
  telegramUpdate(
    token: string,
    payload: { token?: string; enabled?: boolean; userId?: string },
  ) {
    return apiFetch<TelegramIntegration>('/api/integrations/telegram', token, {
      method: 'POST',
      body: JSON.stringify(payload),
    });
  },
  /** The LLM provider catalog with key presence (never the keys). */
  providerSettings(token: string) {
    return apiFetch<ProviderSettings>('/api/settings/providers', token, { method: 'GET' });
  },
  /**
   * Saves LLM provider settings: `{provider, apiKey?, baseUrl?}` for one
   * provider and/or `{defaultProvider?, defaultModel?}`. Stored encrypted in
   * config.json; the providers reload with the new keys.
   */
  saveProviderSettings(
    token: string,
    payload: {
      provider?: string;
      apiKey?: string;
      baseUrl?: string;
      defaultProvider?: string;
      defaultModel?: string;
    },
  ) {
    return apiFetch<ProviderSettings>('/api/settings/providers', token, {
      method: 'POST',
      body: JSON.stringify(payload),
    });
  },
  /**
   * Starts a disposable copy of the backend container and returns the new
   * inventory row pointing at its IP. Deleting that row destroys it.
   */
  createDisposableContainer(token: string, desktop: 'xfce' | 'kde' = 'xfce', network: boolean = true) {
    return apiFetch<InventoryServer>('/api/inventory/disposable', token, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ desktop, network }),
    });
  },
  /**
   * Uploads a finished session recording. The backend stores it under
   * data/artifacts/session-recording using the recording start time in the name.
   */
  async uploadRecording(token: string, payload: RecordingUpload): Promise<RecordingInfo> {
    const ext = payload.blob.type.includes('mp4') ? 'mp4' : 'webm';
    const stamp = new Date(payload.startedAt).toISOString().replace(/[:.]/g, '-');
    const form = new FormData();
    form.append('file', payload.blob, `session-recording-${stamp}.${ext}`);
    form.append('sessionId', payload.sessionId);
    form.append('sessionIp', payload.sessionIp);
    form.append('startedAt', new Date(payload.startedAt).toISOString());
    if (payload.append) {
      form.append('append', '1');
      if (payload.name) {
        form.append('name', payload.name);
      }
    }

    const headers: Record<string, string> = {};
    if (token) {
      headers['Authorization'] = `Bearer ${token}`;
    }
    const res = await fetch(`${CONFIG.BACKEND_URL}/api/recordings`, {
      method: 'POST',
      credentials: 'include',
      headers,
      body: form,
    });
    if (!res.ok) {
      const text = await res.text().catch(() => res.statusText);
      let msg = text;
      try {
        const parsed = JSON.parse(text);
        if (parsed?.error) msg = parsed.error;
      } catch {
        // plain text error
      }
      throw new Error(msg || `HTTP ${res.status}`);
    }
    return res.json() as Promise<RecordingInfo>;
  },
  listRecordings(token: string) {
    return apiFetch<{ recordings: RecordingInfo[] }>('/api/recordings', token, { method: 'GET' });
  },
  /** Whisper (local voice input): model catalog, downloads and selection. */
  whisperStatus(token: string) {
    return apiFetch<WhisperStatus>('/api/whisper/status', token, { method: 'GET' });
  },
  whisperSelect(token: string, model: string) {
    return apiFetch<WhisperStatus>('/api/whisper/selection', token, {
      method: 'PUT',
      body: JSON.stringify({ model }),
    });
  },
  whisperDownload(token: string, model: string) {
    return apiFetch<WhisperStatus>(`/api/whisper/models/${encodeURIComponent(model)}/download`, token, {
      method: 'POST',
    });
  },
  whisperCancelDownload(token: string, model: string) {
    return apiFetch<WhisperStatus>(`/api/whisper/models/${encodeURIComponent(model)}/cancel`, token, {
      method: 'POST',
    });
  },
  whisperDelete(token: string, model: string) {
    return apiFetch<WhisperStatus>(`/api/whisper/models/${encodeURIComponent(model)}`, token, {
      method: 'DELETE',
    });
  },
};
