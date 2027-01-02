/**
 * UI state that survives a page refresh: which sidebar tab is open, the
 * settings section, whether a workspace is zoomed, the per-workspace settings
 * panel, the inventory filter / disposable desktop choice and the engines view
 * selection. Stored in localStorage under one key — like the stream transport
 * and full/delta toggles — so it needs no backend route or database change.
 *
 * The selected workspace and each workspace's model/engine picker are already
 * persisted by the backend (`/api/user/preferences` and
 * `/api/workspaces/:id/selection`) and restored on load.
 */

export type NavTab = 'workspaces' | 'inventory' | 'engines' | 'settings';
export type SettingsSection = 'integrations' | 'providers';
export type DisposableDesktop = 'xfce' | 'kde';

export interface UiState {
  nav: NavTab;
  settingsSection: SettingsSection;
  expanded: boolean;
  settingsOpen: Record<string, boolean>;
  settingsTabs: Record<string, Record<string, string>>;
  inventoryFilter: string;
  disposableDesktop: DisposableDesktop;
  disposableNetwork: boolean;
  engineView: string;
  conceptQuery: string;
  conceptKind: string;
  conceptSelected: string;
}

export const UI_STATE_STORAGE_KEY = 'thunderhead.ui.v1';

export const DEFAULT_UI_STATE: UiState = {
  nav: 'workspaces',
  settingsSection: 'integrations',
  expanded: false,
  settingsOpen: {},
  settingsTabs: {},
  inventoryFilter: '',
  disposableDesktop: 'xfce',
  disposableNetwork: true,
  engineView: 'Concept space',
  conceptQuery: '',
  conceptKind: '',
  conceptSelected: 'desktop.applications-button',
};

const isRecord = (v: unknown): v is Record<string, unknown> =>
  typeof v === 'object' && v !== null && !Array.isArray(v);

/** Reads the stored UI state; anything missing or invalid falls back to the defaults. */
export function loadUiState(): UiState {
  const d = DEFAULT_UI_STATE;
  try {
    if (typeof localStorage === 'undefined') return { ...d };
    const raw = localStorage.getItem(UI_STATE_STORAGE_KEY);
    if (!raw) return { ...d };
    const s: unknown = JSON.parse(raw);
    if (!isRecord(s)) return { ...d };
    const nav = s.nav;
    const section = s.settingsSection;
    return {
      nav: nav === 'workspaces' || nav === 'inventory' || nav === 'engines' || nav === 'settings' ? nav : d.nav,
      settingsSection: section === 'providers' ? 'providers' : 'integrations',
      expanded: s.expanded === true,
      settingsOpen: isRecord(s.settingsOpen) ? (s.settingsOpen as Record<string, boolean>) : {},
      settingsTabs: isRecord(s.settingsTabs) ? (s.settingsTabs as Record<string, Record<string, string>>) : {},
      inventoryFilter: typeof s.inventoryFilter === 'string' ? s.inventoryFilter : '',
      disposableDesktop: s.disposableDesktop === 'kde' ? 'kde' : 'xfce',
      disposableNetwork: s.disposableNetwork !== false,
      engineView: typeof s.engineView === 'string' && s.engineView ? s.engineView : d.engineView,
      conceptQuery: typeof s.conceptQuery === 'string' ? s.conceptQuery : '',
      conceptKind: typeof s.conceptKind === 'string' ? s.conceptKind : '',
      conceptSelected:
        typeof s.conceptSelected === 'string' && s.conceptSelected ? s.conceptSelected : d.conceptSelected,
    };
  } catch {
    return { ...d };
  }
}

/** Merges `patch` into the stored UI state (best effort; storage errors are ignored). */
export function saveUiState(patch: Partial<UiState>): void {
  try {
    if (typeof localStorage === 'undefined') return;
    const next = { ...loadUiState(), ...patch };
    localStorage.setItem(UI_STATE_STORAGE_KEY, JSON.stringify(next));
  } catch {
    // Storage disabled/full: the UI state simply won't survive a refresh.
  }
}
