import React from 'react';
import { describe, it, expect, afterEach } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';
import TaskCard from '../components/TaskCard';

afterEach(cleanup);

const base = {
  id: 't1',
  status: 'completed',
  message: 'open a browser',
  sessionId: 's1',
  sessionIp: '127.0.0.1',
  createdAt: 1000,
  completedAt: 2000,
  sequenceNumber: 1,
};
const noop = () => {};

describe('task source tag', () => {
  it('marks a task created by the Telegram integration', () => {
    render(
      <TaskCard
        task={{ ...base, source: 'telegram' }}
        onCancel={noop}
        onActivateUserAssist={noop}
        userAssistActive={false}
        isUserAssistTask={false}
      />,
    );
    const tag = screen.getByText('via telegram');
    expect(tag).toBeTruthy();
    expect(tag.getAttribute('data-source')).toBe('telegram');
  });

  it('does not tag tasks created by the web UI', () => {
    render(
      <TaskCard
        task={{ ...base, source: 'web' }}
        onCancel={noop}
        onActivateUserAssist={noop}
        userAssistActive={false}
        isUserAssistTask={false}
      />,
    );
    expect(screen.queryByText(/via web/)).toBeNull();
  });
});
