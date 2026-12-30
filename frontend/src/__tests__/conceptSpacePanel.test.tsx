import { describe, it, expect, vi, afterEach } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor } from '@testing-library/react';
import React from 'react';
import ConceptSpacePanel from '../components/ConceptSpacePanel';
import { normalizeSnapshot } from '../conceptSpace';

const snapshot = normalizeSnapshot({
  engine: { name: 'Concept space', fullName: 'Probabilistic concept space', version: '1' },
  env: '1920x1080',
  phase: 'done',
  updatedAt: '2026-12-15T22:00:06Z',
  concepts: 69,
  edges: 135,
  prototypes: 1,
  thresholds: { identify: 0.65, hard: 0.5 },
  frame: { id: 5, width: 1920, height: 1080, pixelsProbed: 33862, pixelsTotal: 2073600, probedShare: 0.016, entropy: 0.008, evidence: 9, proberRuns: 12, readsByProber: { 'pixel.panel-items': 10447 } },
  task: {
    id: 'ep-1', taskId: 'task-1', request: 'open applications menu', phase: 'done', outcome: 'completed',
    summary: 'open applications menu: click applications button, menu appeared after 2507ms',
    startedAt: '2026-12-15T22:00:00Z', updatedAt: '2026-12-15T22:00:06Z',
    target: { conceptId: 'desktop.applications-button', conceptName: 'applications button', actionId: 'act.open', actionName: 'open', by: 'local', confidence: 0.8, tokens: ['open', 'applications', 'menu'] },
    plans: [{ goal: 'act.open', primitive: 'act.click', p: 0.85 }, { goal: 'act.open', primitive: 'act.double-click', p: 0.6, scope: 'desktop.icon' }],
    attempts: [{ index: 1, instanceId: 'i1', rect: { x0: 0, y0: 0, x1: 111, y1: 27 }, posterior: 1, actionId: 'act.click', at: '2026-12-15T22:00:02Z', outcome: 'met', latencyMs: 2507, chain: [] }],
    expectations: [{ conceptId: 'desktop.menu', conceptName: 'menu', relation: 'rel.below', minMs: 150, maxMs: 4000, status: 'met', actualMs: 2507, posterior: 0.85, rect: { x0: 12, y0: 35, x1: 157, y1: 276 }, test: { status: 'confirmed', n: 29, hits: 23, llr: 43.47, p: 1 }, polls: 4 }],
    onScreen: [{ id: 'i1', concept: 'desktop.applications-button', conceptName: 'applications button', rect: { x0: 0, y0: 0, x1: 111, y1: 27 }, anchor: { id: 'e2', concept: 'desktop.panel-button', prober: 'pixel.panel-items', conf: 0.9, rect: { x0: 0, y0: 0, x1: 111, y1: 27 } }, prior: 0.35, logOdds: 7.1, posterior: 0.999, identified: true, chain: [], firstSeen: '2026-12-15T22:00:00Z', confirmations: 1 }],
    instances: [{ id: 'i1', concept: 'desktop.applications-button', conceptName: 'applications button', rect: { x0: 0, y0: 0, x1: 111, y1: 27 }, anchor: { id: 'e2', concept: 'desktop.panel-button', prober: 'pixel.panel-items', conf: 0.9, rect: { x0: 0, y0: 0, x1: 111, y1: 27 } }, prior: 0.35, logOdds: 7.1, posterior: 0.999, identified: true, chain: [] }],
    chain: [
      { order: 0, edgeId: 'anchor:e2', relation: 'candidate', concept: 'desktop.panel-button', conceptName: 'panel button', p: 0.98, pBase: 0.98, status: 'satisfied', conf: 0.9, contribution: 1.08, evidence: [{ id: 'e2', concept: 'desktop.panel-button', prober: 'pixel.panel-items', conf: 0.9, rect: { x0: 0, y0: 0, x1: 111, y1: 27 } }], note: 'proposed by pixel.panel-items' },
      { order: 7, edgeId: 'y', relation: 'requires', concept: 'desktop.label', conceptName: 'text', p: 0.7, pBase: 0.7, optional: true, status: 'satisfied', conf: 1, contribution: 3.15, evidence: [{ id: 'e5', concept: 'desktop.label', prober: 'pixel.text', conf: 1, rect: { x0: 20, y0: 7, x1: 108, y1: 17 }, details: { glyphs: 14 } }], note: 'pixel.text' }
    ],
    timeline: [{ seq: 1, at: '2026-12-15T22:00:00Z', offsetMs: 0, type: 'resolve', note: 'click → applications button' }],
    llmRequests: 0
  },
  onScreen: [{ id: 'i1', concept: 'desktop.applications-button', conceptName: 'applications button', rect: { x0: 0, y0: 0, x1: 111, y1: 27 }, anchor: { id: 'e2', concept: 'desktop.panel-button', prober: 'pixel.panel-items', conf: 0.9, rect: { x0: 0, y0: 0, x1: 111, y1: 27 } }, prior: 0.35, logOdds: 7.1, posterior: 0.999, identified: true, chain: [], firstSeen: '2026-12-15T22:00:00Z', confirmations: 1 }],
  probers: [{ id: 'pixel.text', kind: 'pixel', description: 'Recognizes text as a run of glyph-like pixel clusters.', concepts: ['desktop.label'], runs: 4, avgLatencyMs: 0.2, hits: 1, runtime: { tp: 2, fp: 0, fn: 0, precision: 1, recall: 1, f1: 1, samples: 1 } }],
  beliefs: [{ kind: 'stat', key: 'panel.top', p: 1, pBase: 0 }]
});

// The panel fetches the concept graph on mount, which must never reach the
// network from a unit test.
vi.stubGlobal('fetch', vi.fn(() => Promise.reject(new Error('offline'))));
// vitest runs without globals here, so testing-library does not clean up by itself.
afterEach(cleanup);

describe('ConceptSpacePanel', () => {
  it('shows the request resolved into object and goal, the outcome and the time expectations', () => {
    const onObserve = vi.fn();
    render(<ConceptSpacePanel sessionId="s1" sessionIp="10.0.0.1" isOpen snapshot={snapshot} episodes={[]} busy={false} onObserve={onObserve} />);
    expect(screen.getByText('open applications menu')).toBeTruthy();
    expect(screen.getAllByText('applications button').length).toBeGreaterThan(0);
    expect(screen.getAllByText('open').length).toBeGreaterThan(0);
    expect(screen.getByText(/menu appeared after 2507ms/)).toBeTruthy();
    expect(screen.getByText(/expected 150ms – 4.00s/)).toBeTruthy();
    expect(screen.getByText(/test confirmed · 23\/29 · LLR 43\.5/)).toBeTruthy();
    expect(screen.getByText('open by click · p 0.85')).toBeTruthy();
    expect(screen.getByText('open by double-click (for icon) · p 0.60')).toBeTruthy();
    expect(screen.getByText(/confirmed after 2\.51s/)).toBeTruthy();
  });

  it('lists concepts existing on screen with probability, location and persistence', () => {
    render(<ConceptSpacePanel sessionId="s1" sessionIp="10.0.0.1" isOpen snapshot={snapshot} episodes={[]} busy={false} onObserve={() => {}} />);
    expect(screen.getByText(/Concepts existing on screen now/i)).toBeTruthy();
    // The location shows in the on-screen table and in the chain summary.
    expect(screen.getAllByText('(0,0) 111×27').length).toBeGreaterThan(0);
    expect(screen.getAllByText('1×').length).toBeGreaterThan(0);
    expect(screen.getByText(/14 glyphs/)).toBeTruthy();
    expect(screen.getByText(/33.9k of 2.07M px probed \(1\.60%\)/)).toBeTruthy();
  });

  it('offers teaching by dragging a box on the observation and sends it', async () => {
    const onTeach = vi.fn(async () => null);
    const onImportExamples = vi.fn(async () => 'Learned 2 pixel patterns from the examples.');
    render(<ConceptSpacePanel sessionId="s1" sessionIp="10.0.0.1" isOpen snapshot={snapshot} episodes={[]} busy={false} onObserve={() => {}} onTeach={onTeach} onImportExamples={onImportExamples} />);
    expect(screen.getByText(/teach a pixel pattern/i)).toBeTruthy();
    fireEvent.click(screen.getByText('LEARN FROM EXAMPLES'));
    expect(await screen.findByText(/Learned 2 pixel patterns/)).toBeTruthy();
    // A drag on the overlay teaches the selected concept's box.
    const overlay = document.querySelector('.cs-overlay') as SVGSVGElement;
    overlay.setPointerCapture = () => {};
    overlay.getBoundingClientRect = () => ({ left: 0, top: 0, width: 480, height: 270, right: 480, bottom: 270, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect;
    fireEvent.pointerDown(overlay, { clientX: 48, clientY: 54, pointerId: 1 });
    fireEvent.pointerMove(overlay, { clientX: 144, clientY: 108, pointerId: 1 });
    fireEvent.pointerUp(overlay, { clientX: 144, clientY: 108, pointerId: 1 });
    await waitFor(() => expect(onTeach).toHaveBeenCalledTimes(1));
    const [concept, rect] = onTeach.mock.calls[0] as unknown as [string, { x0: number; y0: number; x1: number; y1: number }];
    expect(concept).toBe('desktop.applications-button');
    expect(rect).toEqual({ x0: 192, y0: 216, x1: 576, y1: 432 });
    expect(await screen.findByText(/^Taught: this is the applications button/)).toBeTruthy();
  });

  it('renders probers with runtime scores and triggers an observation on request', () => {
    const onObserve = vi.fn();
    render(<ConceptSpacePanel sessionId="s1" sessionIp="10.0.0.1" isOpen snapshot={snapshot} episodes={[]} busy={false} onObserve={onObserve} />);
    expect(screen.getByText(/2✓ 0✗ F1 1\.00/)).toBeTruthy();
    fireEvent.click(screen.getByText('OBSERVE NOW'));
    expect(onObserve).toHaveBeenCalledTimes(1);
  });

  it('asks for a session when none is selected', () => {
    render(<ConceptSpacePanel isOpen snapshot={null} episodes={[]} busy={false} onObserve={() => {}} />);
    expect(screen.getByText('NO SESSION SELECTED')).toBeTruthy();
  });

  it('shows the working memory and world timeline the engine reports', () => {
    const withMemory = normalizeSnapshot({
      engine: { name: 'Concept space' }, phase: 'idle',
      memory: {
        entities: [{ id: 'mem-1', conceptId: 'desktop.window', conceptName: 'window', rect: { x0: 100, y0: 100, x1: 700, y1: 500 }, posterior: 0.92, state: 'present', firstSeen: '2026-12-15T22:00:00Z', lastSeen: '2026-12-15T22:00:02Z', seenCount: 3 }],
        facts: [{ key: 'env.de', value: 'xfce', confidence: 0.95, source: 'probe', updatedAt: '2026-12-15T22:00:00Z' }],
        timeline: [
          { seq: 1, at: '2026-12-15T22:00:00Z', kind: 'task-start', summary: 'request: open terminal' },
          { seq: 2, at: '2026-12-15T22:00:02Z', kind: 'goal-met', conceptId: 'program', summary: 'open terminal confirmed', causeSeq: 1 }
        ]
      }
    });
    expect(withMemory.memory?.entities[0].state).toBe('present');
    expect(withMemory.memory?.timeline[1].causeSeq).toBe(1);
    render(<ConceptSpacePanel sessionId="s1" sessionIp="10.0.0.1" isOpen snapshot={withMemory} episodes={[]} busy={false} onObserve={() => {}} />);
    expect(screen.getByText('1 present · 1 facts · 2 events')).toBeTruthy();
    expect(screen.getByText('env.de')).toBeTruthy();
    expect(screen.getByText(/open terminal confirmed/)).toBeTruthy();
  });

  it('shows the goal tree, semantic memory and the semantic reading', () => {
    const withMemory = normalizeSnapshot({
      engine: { name: 'Concept space' }, phase: 'idle',
      memory: {
        goals: [
          { id: 'goal-1', kind: 'long-term', title: 'organize my files', status: 'in-progress', importance: 0.8, progress: 0.5 },
          { id: 'goal-2', kind: 'short-term', title: 'update the system', status: 'waiting', importance: 0.6, progress: 0 }
        ],
        elements: [
          { key: 'constraint:terminal', kind: 'constraint', text: 'never close the terminal', importance: 0.92, confidence: 0.9, source: 'user', tier: 'long-term', count: 1 },
          { key: 'preference:firefox', kind: 'preference', text: 'I prefer Firefox', importance: 0.85, confidence: 0.9, source: 'user', tier: 'long-term', count: 2 }
        ]
      },
      task: {
        id: 'ep-2', taskId: 't2', request: 'click on the file system icon, it looks like little blue rectangle', phase: 'done', outcome: 'completed', summary: 'clicked',
        startedAt: '2026-12-15T22:00:00Z', updatedAt: '2026-12-15T22:00:02Z', attempts: [], expectations: [], onScreen: [], instances: [], chain: [], timeline: [],
        target: { conceptId: 'desktop.icon', conceptName: 'icon', actionId: 'act.click', actionName: 'click', by: 'local', confidence: 0.9 },
        semantics: { text: 'click on the file system icon, it looks like little blue rectangle', kind: 'command', visual: { shapes: [{ shape: 'rectangle' }], colors: [{ family: 'blue', word: 'blue' }], sizes: [{ size: 'small' }], approx: true, qualified: true } }
      }
    });
    render(<ConceptSpacePanel sessionId="s1" sessionIp="10.0.0.1" isOpen snapshot={withMemory} episodes={[]} busy={false} onObserve={() => {}} />);
    expect(screen.getByText(/2 goals · 2 remembered/)).toBeTruthy();
    expect(screen.getByText('semantic reading')).toBeTruthy();
    expect(screen.getByText('≈ small blue rectangle')).toBeTruthy();
    expect(screen.getByText('organize my files')).toBeTruthy();
    expect(screen.getByText('update the system')).toBeTruthy();
    expect(screen.getByText('never close the terminal')).toBeTruthy();
    expect(screen.getByText(/prefer Firefox/)).toBeTruthy();
  });
});
