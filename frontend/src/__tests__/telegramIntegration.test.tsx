import React from 'react';
import { describe, it, expect, vi, afterEach } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import TelegramIntegration from '../components/TelegramIntegration';
import SettingsPanel from '../components/SettingsPanel';

const jsonResponse = (body: unknown) =>
  Promise.resolve({
    ok: true,
    status: 200,
    json: () => Promise.resolve(body),
    text: () => Promise.resolve(JSON.stringify(body)),
  });

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe('Telegram integration section', () => {
  it('shows the bot status from /api/integrations/telegram', async () => {
    const fetchMock = vi.fn(() =>
      jsonResponse({
        configured: true,
        enabled: true,
        running: true,
        username: 'th_test_bot',
        ownerId: 123456789,
        tokenSet: true,
        userId: 'usr_1',
      }),
    );
    vi.stubGlobal('fetch', fetchMock);

    render(<TelegramIntegration active />);
    await waitFor(() => expect(screen.getByTestId('telegram-status')).toBeTruthy());

    expect(fetchMock).toHaveBeenCalled();
    expect(String((fetchMock.mock.calls[0] as unknown[])[0])).toContain('/api/integrations/telegram');
    expect(screen.getByText('@th_test_bot')).toBeTruthy();
    // The owner id is masked by default; clicking reveals it.
    expect(screen.getByText('************')).toBeTruthy();
    expect(screen.queryByText('123456789')).toBeNull();
    fireEvent.click(screen.getByText('************'));
    expect(screen.getByText('123456789')).toBeTruthy();
    expect(screen.getAllByText('yes')).toHaveLength(3);
    // The hint points at the global settings page.
    expect(screen.getByText('Settings → Integrations → Telegram')).toBeTruthy();
  });

  it('reports a bot that is not configured or bound yet', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(() =>
        jsonResponse({ configured: false, enabled: false, running: false, username: '', ownerId: null }),
      ),
    );

    render(<TelegramIntegration active />);
    await waitFor(() => expect(screen.getByTestId('telegram-status')).toBeTruthy());

    expect(screen.getAllByText('no')).toHaveLength(3);
    expect(screen.getByText('not bound yet')).toBeTruthy();
    expect(screen.getByText('—')).toBeTruthy();
  });

  it('does not fetch while the tab is hidden', () => {
    const fetchMock = vi.fn(() => jsonResponse({}));
    vi.stubGlobal('fetch', fetchMock);
    render(<TelegramIntegration active={false} />);
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it('replaces the old placeholder in the settings Integrations tab', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(() => jsonResponse({ configured: false, running: false, username: '', ownerId: null })),
    );
    const { container } = render(
      <SettingsPanel isOpen onClose={() => {}} logs={[]} tokenUsage={0} activeTab="integrations" />,
    );
    const tab = container.querySelector('#integrations-tab');
    expect(tab).toBeTruthy();
    expect(tab?.textContent).toContain('Telegram');
    expect(tab?.textContent).not.toContain('Slack');
    await waitFor(() => expect(screen.getByTestId('telegram-status')).toBeTruthy());
  });
});
