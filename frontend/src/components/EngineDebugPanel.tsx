import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { CONFIG } from '../config';
import { CSSnapshot, CSMemoryView, CSStepView, fmtMs, normalizeSnapshot, shortConcept } from '../conceptSpace';
import { isEngineView, isShowProbedPixels, setEngineView, setShowProbedPixels } from '../engineView';
import './ConceptSpacePanel.css';
import './EngineDebugPanel.css';

/** Live debugging view of the engine (GET /concept-space/debug). */
interface DebugView {
  tunables: { identifyThreshold: number; hardThreshold: number; maxAnchors: number; entropySpike: number; envLearnRate: number };
  step?: CSStepView;
  recordPixels: boolean;
  frameId: number;
  frameAt: string;
  pixels: number;
  probers: Array<{ id: string; kind: string; description: string; runs: number; pixels: number; latencyMs: number; hits: number; realTime: boolean; color: string; rects: Array<{ x0: number; y0: number; x1: number; y1: number }> }>;
}

const num = (v: unknown) => (typeof v === 'number' && Number.isFinite(v) ? v : Number(v) || 0);
const normalizeDebug = (d: any): DebugView => ({
  tunables: {
    identifyThreshold: num(d?.tunables?.identifyThreshold), hardThreshold: num(d?.tunables?.hardThreshold), maxAnchors: num(d?.tunables?.maxAnchors),
    entropySpike: num(d?.tunables?.entropySpike), envLearnRate: num(d?.tunables?.envLearnRate)
  },
  step: d?.step?.enabled ? { enabled: true, paused: !!d.step.paused, kind: d.step.kind ? String(d.step.kind) : undefined, at: d.step.at ? String(d.step.at) : undefined } : undefined,
  recordPixels: !!d?.recordPixels,
  frameId: num(d?.frameId), frameAt: String(d?.frameAt ?? ''), pixels: num(d?.pixels),
  probers: Array.isArray(d?.probers) ? d.probers.map((p: any) => ({
    id: String(p?.id ?? ''), kind: String(p?.kind ?? ''), description: String(p?.description ?? ''), runs: num(p?.runs), pixels: num(p?.pixels),
    latencyMs: num(p?.latencyMs), hits: num(p?.hits), realTime: !!p?.realTime, color: String(p?.color ?? '#888'),
    rects: Array.isArray(p?.rects) ? p.rects.filter((r: any) => r && r.x1 > r.x0 && r.y1 > r.y0).map((r: any) => ({ x0: num(r.x0), y0: num(r.y0), x1: num(r.x1), y1: num(r.y1) })) : []
  })) : []
});

const Section: React.FC<{ title: string; meta?: React.ReactNode; children: React.ReactNode }> = ({ title, meta, children }) => (
  <details className="cs-section" open>
    <summary>
      <div className="cs-section-title">
        <div className="cs-section-name">{title}</div>
        {meta && <div className="cs-section-meta">{meta}</div>}
      </div>
    </summary>
    <div className="cs-section-body">{children}</div>
  </details>
);

const Toggle: React.FC<{ label: string; hint?: string; on: boolean; onChange: (on: boolean) => void }> = ({ label, hint, on, onChange }) => (
  <label className="dbg-toggle" title={hint}>
    <input type="checkbox" checked={on} onChange={e => onChange(e.target.checked)} />
    <span className="dbg-switch" aria-hidden="true" />
    <span className="dbg-toggle-label">{label}{hint && <span className="cs-muted"> — {hint}</span>}</span>
  </label>
);

interface Props {
  targetHost: string | null;
  snapshot: CSSnapshot | null;
  /** The debug tab is actually visible (settings open on the debug tab): only
   *  then does the panel poll — hidden tabs make no requests at all. */
  active: boolean;
}

const EngineDebugPanel: React.FC<Props> = ({ targetHost, snapshot, active }) => {
  const [dbg, setDbg] = useState<DebugView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [tun, setTun] = useState<DebugView['tunables'] | null>(null);
  const [frameTick, setFrameTick] = useState(0);
  const [selectedProber, setSelectedProber] = useState<string | null>(null);

  const url = useCallback((path: string) => CONFIG.getHttpUrl(targetHost ?? '', path), [targetHost]);

  const post = useCallback(async (path: string, body: unknown) => {
    setBusy(true);
    try {
      const res = await fetch(url(path), { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
      const data = await res.json().catch(() => null);
      if (!res.ok) throw new Error(data?.error ?? `HTTP ${res.status}`);
      if (data && data.tunables) setDbg(normalizeDebug(data));
      setError(null);
    } catch (e) {
      setError((e as Error)?.message ?? 'request failed');
    } finally {
      setBusy(false);
    }
  }, [url]);

  // The Tunables form is seeded from the first response only; later polls
  // must not overwrite what the user is editing (and `tun` is deliberately
  // NOT an effect dependency: a fresh object identity per poll re-ran this
  // effect immediately and turned the 1 s poll into a tight request loop).
  const tunSeeded = useRef(false);

  // Poll the debugging view only while the debug tab is visible and the page
  // is in the foreground; the engine's own state comes from the snapshot.
  useEffect(() => {
    if (!targetHost || !active) return;
    let alive = true;
    let id: ReturnType<typeof setInterval> | null = null;
    const load = () => {
      fetch(url('concept-space/debug'))
        .then(r => (r.ok ? r.json() : Promise.reject(new Error(`HTTP ${r.status}`))))
        .then((d: any) => {
          if (!alive) return;
          const v = normalizeDebug(d);
          if (!tunSeeded.current) {
            tunSeeded.current = true;
            setTun(v.tunables);
          }
          setDbg(v);
          setError(null);
        })
        .catch((e: unknown) => alive && setError((e as Error)?.message ?? 'debug view unavailable'));
    };
    const start = () => {
      if (id != null || !alive) return;
      load();
      id = setInterval(load, 1000);
    };
    const stop = () => {
      if (id != null) {
        clearInterval(id);
        id = null;
      }
    };
    const onVisibility = () => {
      if (document.visibilityState === 'visible') start();
      else stop();
    };
    onVisibility();
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      alive = false;
      stop();
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [targetHost, url, active]);

  // The prober overlay image (the engine's frame with evidence areas) ticks
  // once a second, only while the tab is visible.
  useEffect(() => {
    if (!active) return;
    const id = setInterval(() => setFrameTick(t => t + 1), 1000);
    return () => clearInterval(id);
  }, [active]);

  const step = dbg?.step ?? snapshot?.step;
  const task = snapshot?.task;
  const frame = snapshot?.frame;
  const liveProbers = useMemo(() => dbg?.probers.filter(p => p.runs > 0) ?? [], [dbg]);

  const verdict = (index: number, success: boolean) => post('concept-space/debug/verdict', { index, success });

  return (
    <div className="engine-debug">
      {error && <div className="dbg-error">{error}</div>}
      {!targetHost && <div className="cs-muted">Select a session to debug its engine.</div>}

      <Section title="View" meta="what the engine sees">
        <Toggle label="Engine view" hint="session frames show the engine's observation with prober overlays" on={isEngineView()} onChange={setEngineView} />
        <Toggle label="Probed pixels" hint="outline the individual pixels probers read (slows probing)" on={isShowProbedPixels()} onChange={on => { setShowProbedPixels(on); void post('concept-space/debug/pixels', { record: on }); }} />
        <div className="cs-muted">frame #{dbg?.frameId ?? frame?.id ?? 0}{dbg && dbg.pixels > 0 ? ` · ${dbg.pixels} pixel reads recorded` : ''}</div>
      </Section>

      <Section title="Investigation" meta={step ? (step.paused ? `paused: ${step.at}` : 'stepping: on') : 'off'}>
        <Toggle label="Step mode" hint="the engine waits before every phase and action" on={!!step?.enabled} onChange={on => void post('concept-space/debug/step', { enabled: on })} />
        {step?.enabled && (
          <div className="dbg-stepbox">
            <div className="dbg-stepnote">
              {step.paused ? (<><span className={`cs-tag ${step.kind === 'action' ? 'is-bad' : 'is-muted'}`}>{step.kind}</span> <b>{step.at}</b></>) : <span className="cs-muted">running… waits at the next step</span>}
            </div>
            <div className="dbg-stepbtns">
              <button className="dbg-btn is-ok" disabled={!step.paused || busy} onClick={() => void post('concept-space/debug/step', { step: true })}>Step forward</button>
              <button className="dbg-btn is-bad" disabled={!step.paused || step.kind !== 'action' || busy} onClick={() => void post('concept-space/debug/step', { deny: true })}>Deny action</button>
              <button className="dbg-btn" disabled={busy} onClick={() => void post('concept-space/debug/step', { enabled: false })}>Resume all</button>
            </div>
          </div>
        )}
      </Section>

      <Section title="Engine state" meta={task ? `${task.phase} · ${task.request}` : 'idle'}>
        {task ? (
          <div className="dbg-grid">
            <div><span className="cs-muted">goal</span> {task.target ? `${task.target.actionName} ${task.target.conceptName}` : '—'}{task.target?.by ? <span className="cs-muted"> ({task.target.by}, p {task.target.confidence.toFixed(2)})</span> : null}</div>
            <div><span className="cs-muted">outcome</span> {task.outcome || '—'}{task.summary ? <span className="cs-muted"> · {task.summary}</span> : null}</div>
            <div><span className="cs-muted">on screen</span> {snapshot?.onScreen.length ?? 0} concepts · <span className="cs-muted">plans</span> {task.plans.length} · <span className="cs-muted">attempts</span> {task.attempts.length}</div>
            {frame && <div><span className="cs-muted">frame</span> #{frame.id} {frame.width}×{frame.height} · {frame.pixelsProbed} px probed ({(frame.probedShare * 100).toFixed(2)}%) · entropy {frame.entropy.toFixed(3)}</div>}
            <MemoryLine memory={snapshot?.memory} />
          </div>
        ) : <div className="cs-muted">No episode yet: send a request to the agent with the concept-space engine selected.</div>}
        {task && task.timeline.length > 0 && (
          <>
            <div className="cs-label">decisions (latest {Math.min(14, task.timeline.length)})</div>
            <ol className="dbg-timeline">
              {task.timeline.slice(-14).reverse().map(ev => (
                <li key={ev.seq}>
                  <span className="cs-muted">{fmtMs(ev.offsetMs)}</span>{' '}
                  <span className={`cs-tag ${ev.type === 'pause' ? 'is-bad' : ev.type === 'deny' ? 'is-bad' : ev.type === 'resume' || ev.type === 'learn' ? 'is-ok' : 'is-muted'}`}>{ev.type}</span>{' '}
                  {ev.concept ? <span className="cs-clickable">{shortConcept(ev.concept)}</span> : null}
                  {ev.note ? <span> {ev.note}</span> : null}
                </li>
              ))}
            </ol>
          </>
        )}
      </Section>

      <Section title="Verdicts" meta="approve or deny; the engine adopts it, persistently">
        {!task ? <div className="cs-muted">Attempts of the current episode appear here.</div> : (
          <table className="cs-table">
            <thead><tr><th>#</th><th>what</th><th>outcome</th><th>chain</th><th></th></tr></thead>
            <tbody>
              {task.target && (
                <tr>
                  <td className="cs-num">0</td>
                  <td>recognition of <b>{task.target.conceptName}</b></td>
                  <td><span className="cs-tag is-muted">{task.chain.length} items</span></td>
                  <td className="cs-muted">{task.chain.filter(c => c.status === 'satisfied').length}/{task.chain.length} satisfied</td>
                  <td><VerdictBtns busy={busy} on={verdict} index={0} /></td>
                </tr>
              )}
              {task.attempts.map(a => (
                <tr key={a.index}>
                  <td className="cs-num">{a.index}</td>
                  <td>{a.actionId.replace('act.', '')} at ({a.rect.x0},{a.rect.y0})</td>
                  <td><span className={`cs-tag ${a.outcome === 'met' ? 'is-ok' : a.outcome ? 'is-bad' : 'is-muted'}`}>{a.outcome || 'pending'}</span>{a.latencyMs ? <span className="cs-muted"> {fmtMs(a.latencyMs)}</span> : null}</td>
                  <td className="cs-muted">{(a.chain ?? []).filter(c => c.status === 'satisfied').length}/{(a.chain ?? []).length} satisfied</td>
                  <td><VerdictBtns busy={busy} on={verdict} index={a.index} /></td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
        <div className="cs-muted">Approve reinforces the way of acting and the recognition chain behind it; deny weakens them. Both are written to the graph store.</div>
      </Section>

      <Section title="Tunables" meta="applied live and persisted per environment">
        {tun && (
          <div className="dbg-grid dbg-tunables">
            <label>identify threshold <input type="number" step="0.01" min="0.01" max="1" value={tun.identifyThreshold} onChange={e => setTun({ ...tun, identifyThreshold: +e.target.value })} /></label>
            <label>hard threshold <input type="number" step="0.01" min="0.01" max="1" value={tun.hardThreshold} onChange={e => setTun({ ...tun, hardThreshold: +e.target.value })} /></label>
            <label>max anchors <input type="number" step="1" min="1" max="64" value={tun.maxAnchors} onChange={e => setTun({ ...tun, maxAnchors: +e.target.value })} /></label>
            <label>entropy spike <input type="number" step="0.005" min="0.001" max="1" value={tun.entropySpike} onChange={e => setTun({ ...tun, entropySpike: +e.target.value })} /></label>
            <label>env learn rate <input type="number" step="0.05" min="0.01" max="1" value={tun.envLearnRate} onChange={e => setTun({ ...tun, envLearnRate: +e.target.value })} /></label>
            <button className="dbg-btn" disabled={busy} onClick={() => void post('concept-space/debug/tunables', tun)}>Apply</button>
          </div>
        )}
        <div className="cs-muted">identify: posterior needed to call an instance recognized · hard: confidence to confirm a required part · anchors: candidates evaluated per concept · entropy spike: screen change that triggers revalidation · learn rate: how fast environment statistics follow observations.</div>
      </Section>

      <Section title="Probers" meta={`${liveProbers.length} ran on frame #${dbg?.frameId ?? 0} · ${dbg?.probers.filter(p => p.realTime && p.runs > 0).length ?? 0} real-time`}>
        {liveProbers.length === 0 ? <div className="cs-muted">No prober ran on the latest frame yet.</div> : (
          <div className="dbg-probers">
            <div className="dbg-overlay-wrap">
              {active && <img className="dbg-overlay-img" src={url(`concept-space/frame?overlay=1${isShowProbedPixels() ? '&pixels=1' : ''}&live=1&t=${frameTick}`)} alt="engine frame" />}
              {frame && frame.width > 0 && liveProbers.filter(p => !selectedProber || p.id === selectedProber).map(p => p.rects.slice(0, 60).map((r, i) => (
                <div key={`${p.id}:${i}`} className="dbg-rect" title={p.id} style={{ left: `${(r.x0 / frame.width) * 100}%`, top: `${(r.y0 / frame.height) * 100}%`, width: `${((r.x1 - r.x0) / frame.width) * 100}%`, height: `${((r.y1 - r.y0) / frame.height) * 100}%`, borderColor: p.color }} />
              )))}
            </div>
            <table className="cs-table">
              <thead><tr><th></th><th>prober</th><th>runs</th><th>px</th><th>ms</th><th>hits</th></tr></thead>
              <tbody>
                {liveProbers.map(p => (
                  <tr key={p.id} className={selectedProber === p.id ? 'is-selected' : ''} onClick={() => setSelectedProber(selectedProber === p.id ? null : p.id)} title={p.description}>
                    <td><span className="dbg-swatch" style={{ background: p.color }} /></td>
                    <td>{p.id}{p.realTime && <span className="cs-tag is-ok">real-time</span>}<div className="cs-muted">{p.kind} · {p.rects.length} area(s)</div></td>
                    <td className="cs-num">{p.runs}</td>
                    <td className="cs-num">{p.pixels}</td>
                    <td className="cs-num">{p.latencyMs}</td>
                    <td className="cs-num">{p.hits}</td>
                  </tr>
                ))}
              </tbody>
            </table>
            <div className="cs-muted">Click a row to isolate its areas on the frame. Real-time probers run on every delta frame the sentinel captures.</div>
          </div>
        )}
      </Section>
    </div>
  );
};

const VerdictBtns: React.FC<{ busy: boolean; index: number; on: (i: number, ok: boolean) => void }> = ({ busy, index, on }) => (
  <span className="dbg-verdict">
    <button className="dbg-btn is-ok" disabled={busy} onClick={() => on(index, true)} title="mark successful">✓ approve</button>
    <button className="dbg-btn is-bad" disabled={busy} onClick={() => on(index, false)} title="mark failed">✗ deny</button>
  </span>
);

const MemoryLine: React.FC<{ memory?: CSMemoryView }> = ({ memory }) => (
  <div>
    <span className="cs-muted">memory</span> {memory ? `${memory.entities.filter(e => e.state === 'present').length} present · ${memory.facts.length} facts · ${memory.timeline.length} events${memory.goals.length > 0 ? ` · ${memory.goals.length} goals` : ''}${memory.elements.length > 0 ? ` · ${memory.elements.length} remembered` : ''}` : '—'}
    {memory && memory.timeline.length > 0 && <span className="cs-muted"> · last: {memory.timeline[memory.timeline.length - 1].summary}</span>}
  </div>
);

export default EngineDebugPanel;
export { normalizeDebug };
