import React from 'react';
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import SessionContainer from '../components/SessionContainer';

const session = {
  id: 's1',
  ip: '127.0.0.1',
  name: 'Session 1',
  selected: true,
  userAssistSelected: false,
  maximized: false,
  isConnected: false,
};

function renderSession() {
  return render(
    <SessionContainer
      session={session}
      isSelected={true}
      isUserAssistSelected={false}
      userAssistActive={false}
      onSelect={vi.fn()}
      onClose={vi.fn()}
      onToggleMaximize={vi.fn()}
      onActivateUserAssist={vi.fn()}
      deltaMode={false}
    />,
  );
}

function okResponse() {
  return new Response('{"result":"ok"}', {
    status: 200,
    headers: { 'Content-Type': 'application/json' },
  });
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

let canvas: HTMLCanvasElement;

function setupSession() {
  const result = renderSession();
  canvas = result.container.querySelector('canvas') as HTMLCanvasElement;
  expect(canvas).not.toBeNull();
  Object.defineProperty(canvas, 'width', { value: 1000, configurable: true });
  Object.defineProperty(canvas, 'height', { value: 500, configurable: true });
  canvas.getBoundingClientRect = () =>
    ({
      left: 0,
      top: 0,
      right: 500,
      bottom: 250,
      width: 500,
      height: 250,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    }) as DOMRect;
  fireEvent.click(
    screen.getByTitle('Control the cursor in this session: move over the image, click, right-click'),
  );
  return result;
}

const calls: string[] = [];
let fetchMock: ReturnType<typeof vi.fn>;

beforeEach(() => {
  calls.length = 0;
  fetchMock = vi.fn(async (input: RequestInfo | URL) => {
    calls.push(String(input));
    return okResponse();
  });
  vi.stubGlobal('fetch', fetchMock);
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe('session cursor control', () => {
  it('coalesces mouse moves to one in-flight request and sends the latest position', async () => {
    const first = deferred<Response>();
    fetchMock.mockImplementation((input: RequestInfo | URL) => {
      const url = String(input);
      calls.push(url);
      return calls.length === 1 ? first.promise : Promise.resolve(okResponse());
    });
    setupSession();

    // 500x250 display of a 1000x500 frame: client (x,y) maps to frame (2x,2y).
    fireEvent.pointerMove(canvas, { clientX: 50, clientY: 25, pointerId: 1 });
    expect(calls).toHaveLength(1);
    expect(calls[0]).toContain('mouse-move?x=100&y=50');

    // While the first request is still in flight, only the latest position is
    // kept; no additional request is sent.
    fireEvent.pointerMove(canvas, { clientX: 150, clientY: 75, pointerId: 1 });
    fireEvent.pointerMove(canvas, { clientX: 250, clientY: 125, pointerId: 1 });
    expect(calls).toHaveLength(1);

    await act(async () => {
      first.resolve(okResponse());
      await first.promise;
    });

    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1]).toContain('mouse-move?x=500&y=250');
  });

  it('queues a release even when pointer up arrives before the press finishes', async () => {
    const firstMove = deferred<Response>();
    fetchMock.mockImplementation((input: RequestInfo | URL) => {
      calls.push(String(input));
      return calls.length === 1 ? firstMove.promise : Promise.resolve(okResponse());
    });
    setupSession();

    fireEvent.pointerDown(canvas, { button: 0, clientX: 100, clientY: 50, pointerId: 1 });
    fireEvent.pointerUp(canvas, { button: 0, clientX: 100, clientY: 50, pointerId: 1 });

    // The release is queued behind the move + press, so it cannot be lost.
    expect(calls).toHaveLength(1);
    await act(async () => {
      firstMove.resolve(okResponse());
      await firstMove.promise;
    });

    await waitFor(() => expect(calls).toHaveLength(4));
    expect(calls[0]).toContain('mouse-move?x=200&y=100');
    expect(calls[1]).toContain('mouse-press?button=left');
    expect(calls[2]).toContain('mouse-move?x=200&y=100');
    expect(calls[3]).toContain('mouse-release?button=left');
  });

  it('releases the remote button when pointer up happens outside the image', async () => {
    setupSession();
    fireEvent.pointerDown(canvas, { button: 0, clientX: 100, clientY: 50, pointerId: 1 });
    await waitFor(() => expect(calls.some((u) => u.includes('mouse-press?button=left'))).toBe(true));

    fireEvent.pointerUp(window, { button: 0, clientX: 700, clientY: 700, pointerId: 1 });
    await waitFor(() => expect(calls.some((u) => u.includes('mouse-release?button=left'))).toBe(true));
  });

  it('releases the remote button when cursor control is turned off mid-press', async () => {
    setupSession();
    fireEvent.pointerDown(canvas, { button: 0, clientX: 100, clientY: 50, pointerId: 1 });
    await waitFor(() => expect(calls.some((u) => u.includes('mouse-press?button=left'))).toBe(true));

    fireEvent.click(screen.getByTitle('Stop controlling the cursor in this session'));
    await waitFor(() => expect(calls.some((u) => u.includes('mouse-release?button=left'))).toBe(true));
  });
});
