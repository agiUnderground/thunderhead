import React from 'react';
import { describe, it, expect, beforeAll, afterEach, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import App from '../App';

const now = Date.now();

const workspaces = [
  {
    id: 'w1',
    name: 'Workspace One',
    isDefault: true,
    fps: 5,
    tokenUsage: 0,
    networkUsage: 0,
    createdAt: now,
    updatedAt: now,
    sessions: [],
    tasks: [],
  },
];

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });
}

const createdServer = {
  id: 'd1',
  name: 'disposable-kde',
  ip: '172.18.0.9',
  description: 'Disposable KDE container',
  isDisposable: true,
  desktop: 'kde',
  containerId: 'cid1',
  createdAt: now,
  updatedAt: now,
};

let resolveCreate: (res: Response) => void = () => {};
let createRequests: Array<{ desktop: string; network: boolean }> = [];

beforeAll(() => {
  const rect = (left: number, top: number, right: number, bottom: number) =>
    ({ left, top, right, bottom, width: right - left, height: bottom - top, x: left, y: top, toJSON: () => ({}) }) as DOMRect;
  HTMLElement.prototype.getBoundingClientRect = function () {
    return rect(0, 0, 0, 0);
  };
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  );
  vi.stubGlobal(
    'WebSocket',
    class {
      close() {}
      addEventListener() {}
      removeEventListener() {}
      send() {}
    }
  );
  localStorage.setItem(
    'ua_auth',
    JSON.stringify({
      token: 'test-token',
      expiresAt: now + 86400000,
      user: { id: 'u1', username: 'tester', activeWorkspaceId: 'w1' },
    })
  );
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.includes('/api/auth/me')) {
        return jsonResponse({ user: { id: 'u1', username: 'tester', activeWorkspaceId: 'w1' }, expiresAt: now + 86400000 });
      }
      if (url.includes('/api/capabilities')) {
        return jsonResponse({ disposableContainers: true });
      }
      if (url.includes('/api/workspaces') && !url.includes('/state')) {
        return jsonResponse({ workspaces });
      }
      if (url.includes('/api/inventory/disposable')) {
        createRequests.push(JSON.parse(String(init?.body ?? '{}')));
        return new Promise<Response>((resolve) => {
          resolveCreate = resolve;
        });
      }
      if (url.includes('/api/inventory')) {
        return jsonResponse({ servers: [] });
      }
      if (url.includes('/execution-state')) {
        return jsonResponse({ tasks: [] });
      }
      return jsonResponse({ result: 'ok' });
    })
  );
});

afterEach(() => {
  vi.clearAllMocks();
});

describe('Inventory disposable creation across navigation', () => {
  it('keeps the creating state and chosen options when switching away and back', async () => {
    createRequests = [];
    render(<App />);

    const inventoryNav = await waitFor(() => {
      const el = screen.getByTitle('Inventory');
      expect(el).toBeTruthy();
      return el as HTMLElement;
    });
    fireEvent.click(inventoryNav);

    const startBtn = await waitFor(() => screen.getByRole('button', { name: /Start disposable container/i }) as HTMLButtonElement);
    await waitFor(() => expect((screen.getByRole('button', { name: /Start disposable container/i }) as HTMLButtonElement).disabled).toBe(false));

    fireEvent.click(screen.getByRole('radio', { name: /KDE/ }));
    fireEvent.click(startBtn);
    await waitFor(() => expect(createRequests).toEqual([{ desktop: 'kde', network: true }]));
    expect(screen.getByText('Creating…')).toBeTruthy();
    expect(document.querySelector('.inventory-spinner')).toBeTruthy();

    // Switch to Workspaces: InventoryView unmounts, the creation runs on.
    fireEvent.click(screen.getByTitle('Workspaces'));
    await waitFor(() => expect(screen.queryByText('Creating…')).toBeNull());

    // Back to Inventory: the spinner and the chosen desktop are still there.
    fireEvent.click(screen.getByTitle('Inventory'));
    await waitFor(() => expect(screen.getByText('Creating…')).toBeTruthy());
    expect(document.querySelector('.inventory-spinner')).toBeTruthy();
    expect(screen.getByRole('radio', { name: /KDE/ }).getAttribute('aria-checked')).toBe('true');

    // The build finishes: the new container joins the inventory list.
    resolveCreate(jsonResponse(createdServer));
    await waitFor(() => expect(screen.getByText('disposable-kde')).toBeTruthy());
    await waitFor(() => expect(screen.queryByText('Creating…')).toBeNull());
  });
});
