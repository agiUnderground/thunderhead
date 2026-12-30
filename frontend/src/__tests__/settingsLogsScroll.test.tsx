import React from 'react';
import { describe, it, expect, vi, afterEach } from 'vitest';
import { cleanup, fireEvent, render } from '@testing-library/react';
import SettingsPanel from '../components/SettingsPanel';

// The panel's debug/voice panels must never reach the network from a test.
vi.stubGlobal('fetch', vi.fn(() => Promise.reject(new Error('offline'))));

const setScrollGeometry = (el: HTMLElement, scrollHeight: number, clientHeight: number) => {
  Object.defineProperty(el, 'scrollHeight', { configurable: true, get: () => scrollHeight });
  Object.defineProperty(el, 'clientHeight', { configurable: true, get: () => clientHeight });
};

const renderPanel = (logs: string[]) => (
  <SettingsPanel isOpen onClose={() => {}} logs={logs} tokenUsage={0} activeTab="logs" />
);

describe('SettingsPanel logs auto-follow', () => {
  afterEach(cleanup);

  it('follows new log lines while at the bottom', () => {
    const { container, rerender } = render(renderPanel(['line 1', 'line 2']));
    const logsEl = container.querySelector('.logs-content') as HTMLElement;
    expect(logsEl).toBeTruthy();
    setScrollGeometry(logsEl, 500, 200);
    logsEl.scrollTop = 300; // at the bottom
    fireEvent.scroll(logsEl);

    rerender(renderPanel(['line 1', 'line 2', 'line 3']));
    expect(logsEl.scrollTop).toBe(500);
  });

  it('stops following after the reader scrolls up and resumes at the bottom', () => {
    const { container, rerender } = render(renderPanel(['line 1', 'line 2']));
    const logsEl = container.querySelector('.logs-content') as HTMLElement;
    setScrollGeometry(logsEl, 500, 200);
    logsEl.scrollTop = 0;

    // The reader scrolls up to read earlier lines.
    logsEl.scrollTop = 120;
    fireEvent.scroll(logsEl);

    // New lines arrive; the view stays where the reader put it.
    rerender(renderPanel(['line 1', 'line 2', 'line 3']));
    expect(logsEl.scrollTop).toBe(120);
    rerender(renderPanel(['line 1', 'line 2', 'line 3', 'line 4']));
    expect(logsEl.scrollTop).toBe(120);

    // Back at the bottom (within the follow threshold): the log follows again.
    logsEl.scrollTop = 290; // 500 - 290 - 200 = 10 <= 24
    fireEvent.scroll(logsEl);
    rerender(renderPanel(['line 1', 'line 2', 'line 3', 'line 4', 'line 5']));
    expect(logsEl.scrollTop).toBe(500);
  });
});
