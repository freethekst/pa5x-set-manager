import { Details, Link, Problem, formatBytes, formatCount } from "./api";
import { ChevronIcon } from "./Icons";

export type DockTab = "properties" | "parts" | "problems";

interface Props {
  /** Collapsed, the panel is one line: its tabs and a summary of the selected item. */
  open: boolean;
  onToggle: () => void;
  tab: DockTab;
  onTab: (t: DockTab) => void;
  details: Details | null;
  detailsError: string | null;
  problems: Problem[] | null;
  setName: string | null;
  onOpenItem: (id: string) => void;
}

const SEVERITY_LABEL = { error: "Error", warning: "Warning", info: "Note" } as const;
const MAX_PROBLEM_ROWS = 500;
const MAX_LINKS = 400;

function Links({ title, links, empty, onOpenItem }: { title: string; links: Link[]; empty: string; onOpenItem: (id: string) => void }) {
  return (
    <section className="dock-column" aria-label={title}>
      <h3>{title} <span className="count">{formatCount(links.length)}</span></h3>
      <div className="dock-scroll">
        {links.length === 0 && <div className="muted pad">{empty}</div>}
        {links.slice(0, MAX_LINKS).map((l, i) => (
          <div key={`${l.id}:${i}`} className={l.sounding ? "link-row" : "link-row silent"}>
            <span className="link-kind">{l.kind}</span>
            {l.id ? (
              <button className="link" onClick={() => onOpenItem(l.id!)} title="Go to this item">{l.label}</button>
            ) : (
              <span className="warn-text">{l.label}</span>
            )}
            {l.note && <span className="link-note" title={l.note}>{l.note}</span>}
          </div>
        ))}
        {links.length > MAX_LINKS && <div className="muted pad">…and {formatCount(links.length - MAX_LINKS)} more</div>}
      </div>
    </section>
  );
}

function Properties({ details, onOpenItem }: { details: Details; onOpenItem: (id: string) => void }) {
  const isFileProp = (label: string) => label.endsWith("size") && label !== "Sample size";
  return (
    <div className="dock-grid">
      <section className="dock-column" aria-label="Details">
        <h3>{details.kind}: {details.title}</h3>
        <div className="dock-scroll">
          <table className="props">
            <tbody>
              {details.props.map((p) => (
                <tr key={p.label}>
                  <th scope="row">{p.label}</th>
                  <td className={/^(ID|File|Audio file)$/.test(p.label) ? "mono" : undefined}>
                    {isFileProp(p.label) && /^\d+$/.test(p.value) ? formatBytes(Number(p.value)) : p.value}
                  </td>
                </tr>
              ))}
              {details.memory && (
                <tr>
                  <th scope="row">Memory cost</th>
                  <td>
                    {details.memory.samples === 0
                      ? "none (no user samples)"
                      : `${formatCount(details.memory.samples)} samples · ${formatBytes(details.memory.sample_bytes)} · preload ${formatBytes(details.memory.preload_bytes)}`}
                  </td>
                </tr>
              )}
            </tbody>
          </table>
          {details.problems.map((p, i) => (
            <div key={i} className={`item-problem ${p.severity}`}>
              <strong>{SEVERITY_LABEL[p.severity]}:</strong> {p.message}
            </div>
          ))}
        </div>
      </section>
      <Links title="Uses" links={details.uses} empty="Uses nothing in this set." onOpenItem={onOpenItem} />
      <Links title="Used by" links={details.used_by} empty="Nothing in this set uses it." onOpenItem={onOpenItem} />
    </div>
  );
}

function Parts({ details, onOpenItem }: { details: Details; onOpenItem: (id: string) => void }) {
  return (
    <div className="dock-scroll">
      <table className="grid-table">
        <thead>
          <tr>
            <th>Section</th>
            <th>Part</th>
            <th>Sound</th>
            <th className="num">Notes</th>
            <th>State</th>
          </tr>
        </thead>
        <tbody>
          {details.parts.map((p, i) => (
            <tr key={i} className={p.sounding ? undefined : "silent"}>
              <td>{p.group}</td>
              <td>{p.name}</td>
              <td>
                {p.sound_id ? (
                  <button className="link" onClick={() => onOpenItem(p.sound_id!)}>{p.sound}</button>
                ) : (
                  <span className={p.target === "empty" && p.sounding ? "warn-text" : undefined}>{p.sound || "–"}</span>
                )}
              </td>
              <td className="num">{p.notes ? formatCount(p.notes) : ""}</td>
              <td>{p.muted ? "Muted" : p.sounding ? "" : "No notes"}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function Problems({ problems, onOpenItem }: { problems: Problem[]; onOpenItem: (id: string) => void }) {
  if (problems.length === 0) return <div className="muted pad">No problems found in this set.</div>;
  return (
    <div className="dock-scroll">
      <table className="grid-table">
        <thead>
          <tr>
            <th>Severity</th>
            <th>Where</th>
            <th>Problem</th>
          </tr>
        </thead>
        <tbody>
          {problems.slice(0, MAX_PROBLEM_ROWS).map((p, i) => (
            <tr key={i}>
              <td className={`severity ${p.severity}`}>{SEVERITY_LABEL[p.severity]}</td>
              <td>
                {p.item ? (
                  <button className="link" onClick={() => onOpenItem(p.item!)}>{p.item_label}</button>
                ) : (
                  <span className="mono">{p.file ?? "Set"}</span>
                )}
              </td>
              <td>{p.message}</td>
            </tr>
          ))}
        </tbody>
      </table>
      {problems.length > MAX_PROBLEM_ROWS && (
        <div className="muted pad">Showing the first {MAX_PROBLEM_ROWS} of {formatCount(problems.length)} problems.</div>
      )}
    </div>
  );
}

export function Dock({ open, onToggle, tab, onTab, details, detailsError, problems, setName, onOpenItem }: Props) {
  const hasParts = (details?.parts.length ?? 0) > 0;
  const shown: DockTab = tab === "parts" && !hasParts ? "properties" : tab;
  const tabButton = (key: DockTab, label: string, disabled = false) => (
    <button role="tab" aria-selected={open && shown === key} className={open && shown === key ? "tab selected" : "tab"} disabled={disabled} onClick={() => (open && shown === key ? onToggle() : onTab(key))}>
      {label}
    </button>
  );
  return (
    <div className="dock">
      <div className="tabs" role="tablist" aria-label="Details">
        {tabButton("properties", "Properties")}
        {tabButton("parts", hasParts ? `Parts (${details!.parts.length})` : "Parts", !hasParts)}
        {tabButton("problems", problems ? `Problems (${formatCount(problems.length)})` : "Problems")}
        <span className="dock-summary" title="The selected item">
          {details && (
            <>
              <strong>{details.kind}: {details.title}</strong>
              <span>
                {details.bank ? `${details.bank} · ` : ""}uses {formatCount(details.uses.length)} · used by {formatCount(details.used_by.length)}
                {details.problems.length > 0 ? ` · ${details.problems.length} problem${details.problems.length === 1 ? "" : "s"}` : ""}
              </span>
            </>
          )}
        </span>
        {setName && <span className="muted">{setName}</span>}
        <button className="tab toggle" onClick={onToggle} aria-expanded={open} aria-label={open ? "Collapse the details panel" : "Expand the details panel"} title={open ? "Collapse" : "Expand"}>
          <ChevronIcon up={!open} />
        </button>
      </div>
      {open && <div className="dock-body" role="tabpanel">
        {shown === "problems" ? (
          problems ? <Problems problems={problems} onOpenItem={onOpenItem} /> : <div className="muted pad">Open a set to see its problems.</div>
        ) : detailsError ? (
          <div className="pad error-text">{detailsError}</div>
        ) : !details ? (
          <div className="muted pad">Select an item to see what it uses and what uses it.</div>
        ) : shown === "parts" ? (
          <Parts details={details} onOpenItem={onOpenItem} />
        ) : (
          <Properties details={details} onOpenItem={onOpenItem} />
        )}
      </div>}
    </div>
  );
}
