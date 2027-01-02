import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { CONFIG } from '../config';
import './ExecutionEnginesView.css';
import { loadUiState, saveUiState } from '../uiState';

interface EngineOption {
  name: string;
  version: string;
  description?: string;
  isDefault?: boolean;
}

interface ConceptRow {
  id: string;
  name: string;
  /** Omitted when empty (see all_view on the server). */
  description?: string;
  kind: string;
  aliases?: string[];
  probers?: string[];
  prior: number;
  falsePositive: number;
  assumed?: number;
  salient?: boolean;
  taskable?: boolean;
  passive?: boolean;
  hidden?: boolean;
  attributes?: Record<string, unknown>;
}

interface EdgeRow {
  id: string;
  from: string;
  to: string;
  relation: string;
  p: number;
  /** Omitted when equal to p (see all_view on the server). */
  pPrior?: number;
  meta?: Record<string, unknown>;
  optional?: boolean;
}

const CONCEPT_SPACE = 'Concept space';

const fmtP = (p: number) => (Number.isFinite(p) ? p.toFixed(2) : '—');

/** A probability as a hairline whose filled part is the belief. */
const Prob: React.FC<{ p: number; title?: string }> = ({ p, title }) => (
  <span className="ev-prob" title={title ?? `p = ${fmtP(p)}`}>
    <i style={{ width: `${Math.round(Math.max(0, Math.min(1, p)) * 100)}%` }} />
    <b>{fmtP(p)}</b>
  </span>
);

const json = (v: unknown) => {
  if (v === undefined || v === null) return '';
  try {
    return typeof v === 'string' ? v : JSON.stringify(v);
  } catch {
    return String(v);
  }
};

// TreeChildren renders the structure below a concept: its subkinds (is-a) and
// its parts (has-part), folded past the first level, cycle-safe.
const TreeChildren: React.FC<{ id: string; kidsOf: (id: string) => EdgeRow[]; name: (id: string) => string; select: (id: string) => void; depth: number; path?: string[] }> = ({ id, kidsOf, name, select, depth, path = [] }) => {
  const [open, setOpen] = React.useState(depth < 1);
  const kids = kidsOf(id).filter((e) => !(path ?? []).includes(e.to));
  if (kids.length === 0) return null;
  return (
    <>
      <button
        type="button"
        className="ev-link"
        onClick={(e) => {
          e.stopPropagation();
          setOpen(!open);
        }}
        style={{ marginLeft: depth * 14 }}
      >
        {open ? '▾' : '▸'} consists of ({kids.length})
      </button>
      {open && (
        <ul
          className="ev-tree"
          style={{ marginLeft: 14, paddingLeft: 8, borderLeft: '1px solid #39414e' }}
        >
          {kids.map((k) => (
            <li key={k.id}>
              <button type="button" className="ev-link" onClick={() => select(k.to)}>
                {name(k.to)}
              </button>{' '}
              {k.meta?.visualRoot ? <em className="ev-opt">visual root</em> : null}
              <span className="ev-treerel">{k.relation === 'has-part' ? 'part' : 'subkind'}</span>
              {k.meta?.note ? <span className="ev-treerel">— {String(k.meta.note)}</span> : null}
              <TreeChildren id={k.to} kidsOf={kidsOf} name={name} select={select} depth={depth + 1} path={[...path, k.to]} />
            </li>
          ))}
        </ul>
      )}
    </>
  );
};


// The whole graph (10k concepts, 18k edges) is the same every time the
// catalogue is opened: keep the last decoded copy in memory so coming back to
// this page is instant, and revalidate it in the background.
let catalogueCache: { concepts: ConceptRow[]; edges: EdgeRow[] } | null = null;

/** Fixed row height of the virtualised concept list (see .ev-row in the CSS). */
const ROW_HEIGHT = 30;
const ROW_OVERSCAN = 6;
const NO_EDGES: EdgeRow[] = [];

const ConceptCatalogue: React.FC = () => {
  const [concepts, setConcepts] = useState<ConceptRow[]>(() => catalogueCache?.concepts ?? []);
  const [edges, setEdges] = useState<EdgeRow[]>(() => catalogueCache?.edges ?? []);
  const [loading, setLoading] = useState(() => catalogueCache === null);
  const [error, setError] = useState('');
  const [query, setQuery] = useState(() => loadUiState().conceptQuery);
  const [kind, setKind] = useState(() => loadUiState().conceptKind);
  const [selected, setSelected] = useState(() => loadUiState().conceptSelected);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewHeight, setViewHeight] = useState(600);
  const listRef = useRef<HTMLUListElement>(null);

  // The concept browser's filter and selection survive a refresh.
  useEffect(() => {
    saveUiState({ conceptQuery: query, conceptKind: kind, conceptSelected: selected });
  }, [query, kind, selected]);

  useEffect(() => {
    const controller = new AbortController();
    fetch(`${CONFIG.BACKEND_URL}/concept-space/graph?all=1`, { signal: controller.signal })
      .then((r) => {
        if (!r.ok) throw new Error(`the concept space answered ${r.status}`);
        return r.json();
      })
      .then((d) => {
        const nextConcepts: ConceptRow[] = d.concepts ?? [];
        const nextEdges: EdgeRow[] = d.edges ?? [];
        catalogueCache = { concepts: nextConcepts, edges: nextEdges };
        setConcepts(nextConcepts);
        setEdges(nextEdges);
        setLoading(false);
        setError('');
      })
      .catch((e) => {
        if (e.name === 'AbortError') return;
        setLoading(false);
        // A cached copy (kept while revalidating) stays usable.
        if (!catalogueCache) setError(`The concept space could not be read: ${e.message}`);
      });
    return () => controller.abort();
  }, []);

  // The list is virtualised (10k rows): measure the viewport so only the rows
  // in view (plus a small overscan) are in the DOM.
  useEffect(() => {
    const el = listRef.current;
    if (!el) return;
    const measure = () => setViewHeight(el.clientHeight || 600);
    measure();
    const ro = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(measure) : null;
    ro?.observe(el);
    return () => ro?.disconnect();
  }, []);

  const byID = useMemo(() => new Map(concepts.map((c) => [c.id, c])), [concepts]);
  const kinds = useMemo(() => Array.from(new Set(concepts.map((c) => c.kind))).sort(), [concepts]);
  const kindCounts = useMemo(() => {
    const m = new Map<string, number>();
    for (const c of concepts) m.set(c.kind, (m.get(c.kind) ?? 0) + 1);
    return m;
  }, [concepts]);
  const shown = useMemo(() => {
    const q = query.trim().toLowerCase();
    return concepts
      .filter((c) => (kind ? c.kind === kind : true))
      .filter((c) => {
        if (!q) return true;
        return (
          c.name.toLowerCase().includes(q) ||
          c.id.includes(q) ||
          (c.aliases ?? []).some((a) => a.toLowerCase().includes(q)) ||
          (c.probers ?? []).some((p) => p.includes(q))
        );
      })
      .sort((a, b) => a.name.localeCompare(b.name));
  }, [concepts, query, kind]);

  // A new filter starts at the top; a selection made from a link in the sheet
  // scrolls the list so the selected row is visible.
  useEffect(() => {
    setScrollTop(0);
    if (listRef.current) listRef.current.scrollTop = 0;
  }, [query, kind]);
  useEffect(() => {
    const el = listRef.current;
    if (!el) return;
    const idx = shown.findIndex((c) => c.id === selected);
    if (idx < 0) return;
    const top = idx * ROW_HEIGHT;
    if (top < el.scrollTop || top + ROW_HEIGHT > el.scrollTop + el.clientHeight) {
      const target = Math.max(0, top - Math.floor(el.clientHeight / 2));
      el.scrollTop = target;
      setScrollTop(target);
    }
  }, [selected, shown]);

  // Edge indexes built once: the detail sheet asks for one concept's
  // relations on every render and must not scan all 18k edges each time.
  // Children are what the concept consists of: its parts (has-part out) and
  // its subkinds (is-a arriving into it). An is-a edge leaving the concept
  // points at its KIND — that goes up, never down. The visual root (what the
  // observer sees first) leads.
  const { edgesByFrom, edgesByTo, childrenMap, parentsMap } = useMemo(() => {
    const byFrom = new Map<string, EdgeRow[]>();
    const byTo = new Map<string, EdgeRow[]>();
    const children = new Map<string, EdgeRow[]>();
    const parents = new Map<string, EdgeRow[]>();
    const push = (m: Map<string, EdgeRow[]>, k: string, e: EdgeRow) => {
      const list = m.get(k);
      if (list) list.push(e);
      else m.set(k, [e]);
    };
    for (const e of edges) {
      push(byFrom, e.from, e);
      push(byTo, e.to, e);
      if (e.relation === 'has-part') push(children, e.from, e);
      else if (e.relation === 'is-a' && e.from !== e.to) {
        push(children, e.to, e);
        push(parents, e.to, e);
      }
    }
    const visualRoot = (a: EdgeRow, b: EdgeRow) =>
      Number(Boolean(b.meta?.visualRoot)) - Number(Boolean(a.meta?.visualRoot));
    for (const list of children.values()) list.sort(visualRoot);
    return { edgesByFrom: byFrom, edgesByTo: byTo, childrenMap: children, parentsMap: parents };
  }, [edges]);

  const childrenOf = useCallback((id: string) => childrenMap.get(id) ?? NO_EDGES, [childrenMap]);
  const parentsOf = useCallback((id: string) => parentsMap.get(id) ?? NO_EDGES, [parentsMap]);
  const out = edgesByFrom.get(selected) ?? NO_EDGES;
  const inc = useMemo(
    () => (edgesByTo.get(selected) ?? NO_EDGES).filter((e) => e.from !== selected),
    [edgesByTo, selected]
  );
  const name = (id: string) => byID.get(id)?.name ?? id;
  const current = byID.get(selected);

  // The visible slice of the list (fixed row height → simple windowing).
  const start = Math.max(0, Math.floor(scrollTop / ROW_HEIGHT) - ROW_OVERSCAN);
  const end = Math.min(shown.length, Math.ceil((scrollTop + viewHeight) / ROW_HEIGHT) + ROW_OVERSCAN);
  const visible = shown.slice(start, end);
  const pending = loading && concepts.length === 0;

  const RelationTable: React.FC<{ title: string; rows: EdgeRow[]; other: (e: EdgeRow) => string }> = ({ title, rows, other }) =>
    rows.length === 0 ? null : (
      <section className="ev-section">
        <h3>{title}</h3>
        <table className="ev-table">
          <thead>
            <tr>
              <th>relation</th>
              <th>{title.startsWith('What it') ? 'with' : 'from'}</th>
              <th>p</th>
              <th>learned</th>
              <th>metainfo</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((e) => (
              <tr key={e.id}>
                <td>
                  <code>{e.relation}</code>
                  {e.optional ? <em className="ev-opt"> optional</em> : null}
                </td>
                <td>
                  <button type="button" className="ev-link" onClick={() => setSelected(other(e))} title={other(e)}>
                    {name(other(e))}
                  </button>
                </td>
                <td>
                  <Prob p={e.p} />
                </td>
                <td className="ev-num">{fmtP(e.pPrior ?? e.p)}</td>
                <td className="ev-meta">{json(e.meta)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </section>
    );

  return (
    <div className="ev-catalogue">
      <aside className="ev-list">
        <input
          className="ev-search"
          type="search"
          value={query}
          placeholder={`Search ${concepts.length} concepts, actions, relations…`}
          onChange={(e) => setQuery(e.target.value)}
          aria-label="Search the concept space"
        />
        <div className="ev-kinds" role="tablist" aria-label="Kind">
          <button type="button" role="tab" aria-selected={kind === ''} className={kind === '' ? 'on' : ''} onClick={() => setKind('')}>
            all <b>{concepts.length}</b>
          </button>
          {kinds.map((k) => (
            <button
              key={k}
              type="button"
              role="tab"
              aria-selected={kind === k}
              data-kind={k}
              className={kind === k ? 'on' : ''}
              onClick={() => setKind(k)}
            >
              {k} <b>{kindCounts.get(k) ?? 0}</b>
            </button>
          ))}
        </div>
        <ul
          className="ev-rows"
          ref={listRef}
          onScroll={(e) => setScrollTop(e.currentTarget.scrollTop)}
        >
          {start > 0 && <li aria-hidden="true" style={{ height: start * ROW_HEIGHT }} />}
          {visible.map((c) => (
            <li key={c.id} style={{ height: ROW_HEIGHT }}>
              <button
                type="button"
                data-kind={c.kind}
                className={`ev-row ${c.id === selected ? 'on' : ''}`}
                onClick={() => setSelected(c.id)}
                title={c.id}
              >
                <i className="ev-tick" aria-hidden="true" />
                <span className="ev-row-name">{c.name}</span>
                <span className="ev-row-kind">{c.kind}</span>
              </button>
            </li>
          ))}
          {end < shown.length && (
            <li aria-hidden="true" style={{ height: (shown.length - end) * ROW_HEIGHT }} />
          )}
          {shown.length === 0 && (
            <li className="ev-empty">
              {pending ? 'Loading the concept space…' : `Nothing in the concept space matches “${query}”.`}
            </li>
          )}
        </ul>
      </aside>

      <article className="ev-sheet">
        {!current ? (
          <p className="ev-empty">Choose a concept on the left to see everything known about it.</p>
        ) : (
          <>
            <header className="ev-sheet-head">
              <span className="ev-kind" data-kind={current.kind}>
                {current.kind}
              </span>
              <h2>{current.name}</h2>
              <code className="ev-id">{current.id}</code>
              {current.description ? <p className="ev-desc">{current.description}</p> : null}
              <div className="ev-flags">
                {current.taskable ? <span>can be asked for</span> : null}
                {current.salient ? <span>looked for on every screen</span> : null}
                {current.passive ? <span>recognized, never acted on</span> : null}
                {current.hidden ? <span>hidden from summaries</span> : null}
              </div>
            </header>

            <section className="ev-section">
              <h3>Hierarchy</h3>
              <p className="ev-desc">
                The structure the engine reasons with: what this concept is a kind of (up), and what it consists of (down).
                Click any node to select it.
              </p>
              {parentsOf(selected).length > 0 && (
                <div className="ev-hierblock">
                  <div className="ev-hierlabel">↑ is a kind of</div>
                  <ul className="ev-tree">
                    {parentsOf(selected).map((e) => (
                      <li key={'p' + e.id}>
                        <button type="button" className="ev-link" onClick={() => setSelected(e.from)}>
                          {name(e.from)}
                        </button>
                        <ul className="ev-tree">
                          {parentsOf(e.from).map((e2) => (
                            <li key={'pp' + e2.id}>
                              <button type="button" className="ev-link" onClick={() => setSelected(e2.from)}>
                                {name(e2.from)}
                              </button>
                            </li>
                          ))}
                        </ul>
                      </li>
                    ))}
                  </ul>
                </div>
              )}
              <div className="ev-hierblock">
                <div className="ev-hierlabel">▼ consists of</div>
                <ul className="ev-tree">
                  {childrenOf(selected).map((e) => (
                    <li key={'c' + e.id}>
                      <button type="button" className="ev-link" onClick={() => setSelected(e.to)}>
                        {name(e.to)}
                      </button>{' '}
                      {e.meta?.visualRoot ? <em className="ev-opt">visual root</em> : null}
                      <span className="ev-treerel">{e.relation === 'has-part' ? 'part' : 'subkind'}</span>
                      {e.meta?.note ? <span className="ev-treerel">— {String(e.meta.note)}</span> : null}
                      <TreeChildren id={e.to} kidsOf={childrenOf} name={name} select={setSelected} depth={1} path={[selected, e.to]} />
                    </li>
                  ))}
                  {childrenOf(selected).length === 0 && <li className="ev-treerel">nothing — it is a leaf concept</li>}
                </ul>
              </div>
            </section>
            <section className="ev-section">
              <h3>Beliefs</h3>
              <dl className="ev-facts">
                <dt>prior: on a screen at all</dt>
                <dd>
                  <Prob p={current.prior} />
                </dd>
                <dt>false positive: evidence among random candidates</dt>
                <dd>
                  <Prob p={current.falsePositive} />
                </dd>
                {current.assumed ? (
                  <>
                    <dt>assumed without probing</dt>
                    <dd>
                      <Prob p={current.assumed} />
                    </dd>
                  </>
                ) : null}
                {Object.entries(current.attributes ?? {}).map(([k, v]) => (
                  <React.Fragment key={k}>
                    <dt>{k}</dt>
                    <dd className="ev-meta">{json(v)}</dd>
                  </React.Fragment>
                ))}
              </dl>
            </section>

            {current.aliases?.length ? (
              <section className="ev-section">
                <h3>Also called</h3>
                <p className="ev-aliases">{current.aliases.join(', ')}</p>
              </section>
            ) : null}

            {current.probers?.length ? (
              <section className="ev-section">
                <h3>Recognized by</h3>
                <ul className="ev-probers">
                  {current.probers.map((p) => (
                    <li key={p}>
                      <code>{p}</code>
                    </li>
                  ))}
                </ul>
              </section>
            ) : null}

            <RelationTable title="What it relates to" rows={out} other={(e) => e.to} />
            <RelationTable title="What relates to it" rows={inc} other={(e) => e.from} />
          </>
        )}
        {error ? <p className="ev-error">{error}</p> : null}
      </article>
    </div>
  );
};

const ExecutionEnginesView: React.FC = () => {
  const [engines, setEngines] = useState<EngineOption[]>([]);
  const [selected, setSelected] = useState(() => loadUiState().engineView);
  const [error, setError] = useState('');

  useEffect(() => {
    saveUiState({ engineView: selected });
  }, [selected]);

  useEffect(() => {
    fetch(`${CONFIG.BACKEND_URL}/execution-engines`)
      .then((r) => {
        if (!r.ok) throw new Error(`the server answered ${r.status}`);
        return r.json();
      })
      .then((d) => {
        const list: EngineOption[] = d.engines ?? [];
        setEngines(list);
        // Keep the restored selection when the engine still exists; otherwise
        // fall back to Concept space (or the first engine listed).
        setSelected((prev) =>
          list.some((e) => e.name === prev)
            ? prev
            : list.some((e) => e.name === CONCEPT_SPACE)
              ? CONCEPT_SPACE
              : (list[0]?.name ?? prev)
        );
      })
      .catch((e) => setError(`The engines could not be read: ${e.message}`));
  }, []);

  return (
    <section className="engines-view">
      <header className="engines-head">
        <h1>Execution engines</h1>
        <span className="engines-sub">
          {engines.length ? `${engines.length} engine${engines.length === 1 ? '' : 's'} available` : 'reading the engines…'}
        </span>
      </header>
      {error ? <p className="ev-error">{error}</p> : null}
      <div className="engines-body">
        <nav className="engines-list" aria-label="Engines">
          {engines.map((e) => (
            <button
              key={e.name}
              type="button"
              className={`engines-item ${e.name === selected ? 'on' : ''}`}
              aria-pressed={e.name === selected}
              onClick={() => setSelected(e.name)}
            >
              <span className="engines-item-name">
                {e.name}
                {e.isDefault ? <em className="engines-default"> default</em> : null}
              </span>
              <span className="engines-item-meta">
                v{e.version}
                {e.description ? ` — ${e.description}` : ''}
              </span>
            </button>
          ))}
        </nav>
        <div className="engines-content">
          {selected === CONCEPT_SPACE ? (
            <ConceptCatalogue />
          ) : (
            <div className="engines-notimpl">
              <h2>{selected}</h2>
              <p>Not implemented: this engine has no view yet.</p>
            </div>
          )}
        </div>
      </div>
    </section>
  );
};

export default ExecutionEnginesView;
