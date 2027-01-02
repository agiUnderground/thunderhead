import React, { useEffect, useMemo, useState } from 'react';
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
  description: string;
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
  pPrior: number;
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
const TreeChildren: React.FC<{ id: string; edges: EdgeRow[]; name: (id: string) => string; select: (id: string) => void; depth: number; path?: string[] }> = ({ id, edges, name, select, depth, path = [] }) => {
  const [open, setOpen] = React.useState(depth < 1);
  const kids = edges
    .filter((e) => (e.relation === 'has-part' && e.from === id) || (e.relation === 'is-a' && e.to === id && e.from !== id))
    .filter((e) => !(path ?? []).includes(e.to))
    .sort((a, b) => Number(Boolean(b.meta?.visualRoot)) - Number(Boolean(a.meta?.visualRoot)));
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
              <TreeChildren id={k.to} edges={edges} name={name} select={select} depth={depth + 1} path={[...path, k.to]} />
            </li>
          ))}
        </ul>
      )}
    </>
  );
};


const ConceptCatalogue: React.FC = () => {
  const [concepts, setConcepts] = useState<ConceptRow[]>([]);
  const [edges, setEdges] = useState<EdgeRow[]>([]);
  const [error, setError] = useState('');
  const [query, setQuery] = useState(() => loadUiState().conceptQuery);
  const [kind, setKind] = useState(() => loadUiState().conceptKind);
  const [selected, setSelected] = useState(() => loadUiState().conceptSelected);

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
        setConcepts(d.concepts ?? []);
        setEdges(d.edges ?? []);
      })
      .catch((e) => {
        if (e.name !== 'AbortError') setError(`The concept space could not be read: ${e.message}`);
      });
    return () => controller.abort();
  }, []);

  const byID = useMemo(() => new Map(concepts.map((c) => [c.id, c])), [concepts]);
  const kinds = useMemo(() => Array.from(new Set(concepts.map((c) => c.kind))).sort(), [concepts]);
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

  const current = byID.get(selected);
  // Children are what the concept consists of: its parts (has-part out) and
  // its subkinds (is-a arriving into it). An is-a edge leaving the concept
  // points at its KIND — that goes up, never down.
  // Consists-of: everything the concept is made of — parts, subkinds, and
  // things like the program or the executable file that runs it. The visual
  // root (what the observer sees first) leads.
  const childrenOf = (id: string) =>
    edges
      .filter((e) => (e.relation === 'has-part' && e.from === id) || (e.relation === 'is-a' && e.to === id && e.from !== id))
      .sort((a, b) => Number(Boolean(b.meta?.visualRoot)) - Number(Boolean(a.meta?.visualRoot)));
  const parentsOf = (id: string) => edges.filter((e) => e.relation === 'is-a' && e.to === id && e.from !== id);
  const out = edges.filter((e) => e.from === selected);
  const inc = edges.filter((e) => e.to === selected && e.from !== selected);
  const name = (id: string) => byID.get(id)?.name ?? id;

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
                <td className="ev-num">{fmtP(e.pPrior)}</td>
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
              {k} <b>{concepts.filter((c) => c.kind === k).length}</b>
            </button>
          ))}
        </div>
        <ul className="ev-rows">
          {shown.map((c) => (
            <li key={c.id}>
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
          {shown.length === 0 && <li className="ev-empty">Nothing in the concept space matches “{query}”.</li>}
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
                      <TreeChildren id={e.to} edges={edges} name={name} select={setSelected} depth={1} path={[selected, e.to]} />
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
