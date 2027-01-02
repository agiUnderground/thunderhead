import React from 'react';
import { describe, it, expect, vi, afterEach } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import SettingsView from '../components/SettingsView';
import { UI_STATE_STORAGE_KEY, saveUiState } from '../uiState';

const jsonResponse = (body: unknown) =>
  Promise.resolve({
    ok: true,
    status: 200,
    json: () => Promise.resolve(body),
    text: () => Promise.resolve(JSON.stringify(body)),
  });

const providerList = (hasKey: boolean) => ({
  defaultProvider: 'deepseek',
  defaultModel: 'deepseek-flash',
  configLocked: false,
  providers: [
    {
      id: 'deepseek',
      name: 'DeepSeek',
      baseUrl: 'https://api.deepseek.com/v1',
      hasKey,
      keyHint: hasKey ? '…abcd' : '',
      models: ['deepseek-flash'],
      defaultModel: 'deepseek-flash',
    },
  ],
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  localStorage.clear();
});

describe('Settings → LLM providers: removing an API key', () => {
  it('asks for confirmation before deleting and cancels cleanly', async () => {
    const calls: { url: string; method: string; body?: string }[] = [];
    const fetchMock = vi.fn((url: string, init?: RequestInit) => {
      calls.push({ url: String(url), method: init?.method ?? 'GET', body: init?.body as string });
      if (String(url).includes('/api/settings/providers')) {
        return jsonResponse(providerList(true));
      }
      return jsonResponse({ configured: false, running: false, username: '', ownerId: null });
    });
    vi.stubGlobal('fetch', fetchMock);

    render(<SettingsView authToken="tok" userId="usr_1" />);
    fireEvent.click(screen.getByText('LLM providers'));
    await waitFor(() => expect(screen.getByTestId('remove-key-deepseek')).toBeTruthy());

    // Clicking Remove key opens the confirmation; the key is not deleted yet.
    fireEvent.click(screen.getByTestId('remove-key-deepseek'));
    expect(screen.getByRole('dialog')).toBeTruthy();
    expect(screen.getByText(/Remove the API key for/i)).toBeTruthy();
    expect(calls.filter(c => c.method === 'POST')).toHaveLength(0);

    // Cancel closes it without any request.
    fireEvent.click(screen.getByText('Cancel'));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(calls.filter(c => c.method === 'POST')).toHaveLength(0);
    expect(screen.getByTestId('remove-key-deepseek')).toBeTruthy();
  });

  it('sends an empty apiKey after confirmation and shows the key as removed', async () => {
    const posts: string[] = [];
    let hasKey = true;
    vi.stubGlobal(
      'fetch',
      vi.fn((url: string, init?: RequestInit) => {
        if (String(url).includes('/api/settings/providers')) {
          if (init?.method === 'POST') {
            posts.push(String(init.body));
            hasKey = false;
          }
          return jsonResponse(providerList(hasKey));
        }
        return jsonResponse({ configured: false, running: false, username: '', ownerId: null });
      }),
    );

    render(<SettingsView authToken="tok" userId="usr_1" />);
    fireEvent.click(screen.getByText('LLM providers'));
    await waitFor(() => expect(screen.getByTestId('remove-key-deepseek')).toBeTruthy());

    fireEvent.click(screen.getByTestId('remove-key-deepseek'));
    fireEvent.click(screen.getByTestId('confirm-remove-key'));

    await waitFor(() => expect(posts).toHaveLength(1));
    expect(JSON.parse(posts[0])).toEqual({ provider: 'deepseek', apiKey: '' });
    await waitFor(() => expect(screen.getByText(/Removed the API key for DeepSeek/i)).toBeTruthy());
    await waitFor(() => expect(screen.queryByTestId('remove-key-deepseek')).toBeNull());
    expect(screen.getByText('no key')).toBeTruthy();
  });
});

describe('SettingsView remembers its section across a refresh', () => {
  it('opens on the last section and saves a change', async () => {
    saveUiState({ settingsSection: 'providers' });
    vi.stubGlobal(
      'fetch',
      vi.fn(() => jsonResponse(providerList(true))),
    );
    render(<SettingsView authToken="tok" userId="usr_1" />);
    // Restored straight to LLM providers (no click needed).
    await waitFor(() => expect(screen.getByTestId('settings-providers')).toBeTruthy());

    cleanup();
    saveUiState({ settingsSection: 'integrations' });
    vi.stubGlobal(
      'fetch',
      vi.fn((url: string) =>
        String(url).includes('/api/settings/providers')
          ? jsonResponse(providerList(true))
          : jsonResponse({ configured: false, running: false, username: '', ownerId: null }),
      ),
    );
    render(<SettingsView authToken="tok" userId="usr_1" />);
    fireEvent.click(screen.getByText('LLM providers'));
    await waitFor(() => expect(screen.getByTestId('settings-providers')).toBeTruthy());
    const stored = JSON.parse(localStorage.getItem(UI_STATE_STORAGE_KEY) ?? '{}');
    expect(stored.settingsSection).toBe('providers');
  });
});
