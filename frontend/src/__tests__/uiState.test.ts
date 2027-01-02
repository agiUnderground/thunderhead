import { describe, it, expect, beforeEach } from 'vitest';
import { DEFAULT_UI_STATE, UI_STATE_STORAGE_KEY, loadUiState, saveUiState } from '../uiState';

beforeEach(() => {
  localStorage.clear();
});

describe('UI state survives a refresh (localStorage, no backend)', () => {
  it('returns the defaults when nothing is stored', () => {
    expect(loadUiState()).toEqual(DEFAULT_UI_STATE);
  });

  it('merges partial updates and round-trips them', () => {
    saveUiState({ nav: 'inventory', inventoryFilter: 'kde' });
    saveUiState({ expanded: true, disposableDesktop: 'kde', disposableNetwork: false });
    const s = loadUiState();
    expect(s.nav).toBe('inventory');
    expect(s.inventoryFilter).toBe('kde');
    expect(s.expanded).toBe(true);
    expect(s.disposableDesktop).toBe('kde');
    expect(s.disposableNetwork).toBe(false);
    // The other fields keep their defaults.
    expect(s.settingsSection).toBe('integrations');
    expect(s.engineView).toBe('Concept space');
  });

  it('keeps the settings section, per-workspace settings panel and engines selection', () => {
    saveUiState({
      nav: 'settings',
      settingsSection: 'providers',
      settingsOpen: { w1: true },
      settingsTabs: { w1: { telegram: 'on' } },
      engineView: 'Other engine',
      conceptKind: 'window',
      conceptQuery: 'button',
      conceptSelected: 'desktop.menu',
    });
    const s = loadUiState();
    expect(s.nav).toBe('settings');
    expect(s.settingsSection).toBe('providers');
    expect(s.settingsOpen).toEqual({ w1: true });
    expect(s.settingsTabs).toEqual({ w1: { telegram: 'on' } });
    expect(s.engineView).toBe('Other engine');
    expect(s.conceptKind).toBe('window');
    expect(s.conceptQuery).toBe('button');
    expect(s.conceptSelected).toBe('desktop.menu');
  });

  it('falls back to the defaults for corrupt or unknown stored values', () => {
    localStorage.setItem(UI_STATE_STORAGE_KEY, '{not json');
    expect(loadUiState()).toEqual(DEFAULT_UI_STATE);
    localStorage.setItem(
      UI_STATE_STORAGE_KEY,
      JSON.stringify({ nav: 'bogus', settingsSection: 7, disposableNetwork: 'no', expanded: 'yes' }),
    );
    const s = loadUiState();
    expect(s.nav).toBe('workspaces');
    expect(s.settingsSection).toBe('integrations');
    expect(s.disposableNetwork).toBe(true);
    expect(s.expanded).toBe(false);
  });
});
