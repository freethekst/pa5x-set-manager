import { useEffect, useRef, useState } from "react";
import {
  BankInfo, CleanupOptions, Command, Meter, Numbering, Plan, Row, SaveReport, errorText, formatBytes, formatCount, listItems,
  inDesktopApp, listProblems, pickFolder, previewCommand, revealInExplorer,
} from "./api";

function Modal({ title, onClose, children, wide }: { title: string; onClose: () => void; children: React.ReactNode; wide?: boolean }) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onClose]);
  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className={wide ? "modal wide" : "modal"} role="dialog" aria-modal="true" aria-label={title}>
        <h2>{title}</h2>
        {children}
      </div>
    </div>
  );
}

export function RenameDialog({ name, onRename, onClose, title = "Rename", label = "Name (the keyboard shows the file name)", action = "Rename" }: {
  name: string; onRename: (name: string) => Promise<unknown>; onClose: () => void; title?: string; label?: string; action?: string;
}) {
  const [value, setValue] = useState(name);
  const [error, setError] = useState<string | null>(null);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => input.current?.select(), []);
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (value === name) return onClose();
    try {
      await onRename(value);
      onClose();
    } catch (x) {
      setError(errorText(x));
    }
  };
  return (
    <Modal title={title} onClose={onClose}>
      <form onSubmit={submit}>
        <label className="field">
          <span>{label}</span>
          <input ref={input} value={value} maxLength={40} onChange={(e) => setValue(e.target.value)} autoFocus />
        </label>
        {error && <p className="error-text">{error}</p>}
        <div className="modal-buttons">
          <button type="submit" className="button primary">{action}</button>
          <button type="button" className="button" onClick={onClose}>Cancel</button>
        </div>
      </form>
    </Modal>
  );
}

const SEPARATOR_SAMPLE = { space: " ", dash: "- ", dot: "." } as const;

export function NumberingDialog({ bank, current, onApply, onClose }: {
  bank: BankInfo;
  current: Numbering | undefined;
  onApply: (numbering: Numbering | null) => Promise<unknown>;
  onClose: () => void;
}) {
  const [width, setWidth] = useState(current?.width ?? 3);
  const [separator, setSeparator] = useState<Numbering["separator"]>(current?.separator ?? "space");
  const [error, setError] = useState<string | null>(null);
  const run = async (numbering: Numbering | null) => {
    try {
      await onApply(numbering);
      onClose();
    } catch (x) {
      setError(errorText(x));
    }
  };
  const sample = `${String(4).padStart(width, "0")}${SEPARATOR_SAMPLE[separator]}galbi`;
  return (
    <Modal title={`Numbering: ${bank.name}`} onClose={onClose}>
      <p>
        Number names by position. Existing numbers are replaced, not stacked, and they follow the order after
        every reorder or move while this is on{current ? " (it is on for this bank)" : ""}.
      </p>
      <div className="field-row">
        <label className="field">
          <span>Digits</span>
          <select value={width} onChange={(e) => setWidth(Number(e.target.value))}>
            <option value={2}>2 (01)</option>
            <option value={3}>3 (001)</option>
          </select>
        </label>
        <label className="field">
          <span>Separator</span>
          <select value={separator} onChange={(e) => setSeparator(e.target.value as Numbering["separator"])}>
            <option value="space">Space</option>
            <option value="dash">Dash</option>
            <option value="dot">Dot</option>
          </select>
        </label>
        <div className="field">
          <span>Example</span>
          <code>{sample}</code>
        </div>
      </div>
      {error && <p className="error-text">{error}</p>}
      <div className="modal-buttons">
        <button className="button primary" onClick={() => run({ width, separator })}>Number names</button>
        <button className="button" onClick={() => run(null)}>Remove numbers</button>
        <button className="button" onClick={onClose}>Cancel</button>
      </div>
    </Modal>
  );
}

function MemoryTable({ before, after }: { before: Meter[]; after: Meter[] }) {
  const show = (m: Meter, v: number) => (m.bytes ? formatBytes(v) : formatCount(v));
  return (
    <table className="grid-table compact">
      <thead>
        <tr><th>Memory</th><th className="num">Before</th><th className="num">After</th><th className="num">Maximum</th><th className="num">Full</th></tr>
      </thead>
      <tbody>
        {after.map((m, i) => {
          const percent = m.max ? (m.used * 100) / m.max : null;
          return (
            <tr key={m.key}>
              <td>{m.label}</td>
              <td className="num">{show(m, before[i]?.used ?? m.used)}</td>
              <td className="num">{show(m, m.used)}</td>
              <td className="num">{m.max === null ? "–" : show(m, m.max)}</td>
              <td className={`num${percent !== null && percent > 100 ? " error-text" : percent !== null && percent >= 90 ? " warn-text" : ""}`}>
                {percent === null ? "" : `${percent.toFixed(1)}%`}
              </td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

/** Save As New Set: the plan to review, where to write it, then the result. */
export function SaveDialog({ version, root, suggested, onPlan, onExport, onOpenSaved, onClose }: {
  /** Goes up with every edit: the plan is worked out again, so what is written is what was reviewed. */
  version: number;
  root: string;
  /** Where to offer to save; for a new set, which has no folder of its own yet. */
  suggested?: string;
  /** Both wait for edits that are still on their way. */
  onPlan: () => Promise<Plan>;
  onExport: (dest: string) => Promise<SaveReport>;
  onOpenSaved: (dest: string) => void;
  onClose: () => void;
}) {
  const [plan, setPlan] = useState<Plan | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [report, setReport] = useState<SaveReport | null>(null);
  const [dest, setDest] = useState(() => {
    if (suggested) return suggested;
    const today = new Date().toISOString().slice(0, 10);
    return `${root.replace(/\.kst$/i, "").replace(/[\\/]+$/, "")} (edited ${today}).KST`;
  });

  useEffect(() => {
    let cancelled = false;
    setPlan(null);
    setError(null);
    onPlan().then((p) => !cancelled && setPlan(p)).catch((e) => !cancelled && setError(errorText(e)));
    return () => {
      cancelled = true;
    };
  }, [version]);

  const browse = async () => {
    const folder = await pickFolder("Folder to save the new set in", dest);
    if (!folder) return;
    const name = dest.split(/[\\/]/).pop() ?? "New.KST";
    setDest(`${folder.replace(/[\\/]+$/, "")}\\${name}`);
  };
  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      setReport(await onExport(dest));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSaving(false);
    }
  };

  if (report) {
    return (
      <Modal title="Set exported" onClose={onClose}>
        <p>The new set was written, opened again and checked against the plan.</p>
        <table className="props"><tbody>
          <tr><th>Folder</th><td className="mono">{report.dest}</td></tr>
          <tr><th>Files</th><td>{formatCount(report.files_copied)} copied unchanged · {formatCount(report.files_rewritten)} rewritten</td></tr>
          <tr><th>Size</th><td>{formatBytes(report.bytes)}</td></tr>
          <tr><th>Time</th><td>{(report.write_ms / 1000).toFixed(1)} s to write · {(report.verify_ms / 1000).toFixed(1)} s to verify</td></tr>
        </tbody></table>
        <p className="muted">The set you started from was not changed. Your work stays open here, so you can go on and export again.</p>
        <div className="modal-buttons">
          <button className="button primary" onClick={() => onOpenSaved(report.dest)} title="Close this set and open the one just written">Open the Saved Set</button>
          {inDesktopApp && <button className="button" onClick={() => revealInExplorer(report.dest).catch(() => {})}>Show in Explorer</button>}
          <button className="button" onClick={onClose}>Close</button>
        </div>
      </Modal>
    );
  }

  const blocked = !plan || plan.errors.length > 0;
  return (
    <Modal title="Export as New Set" onClose={saving ? () => {} : onClose} wide>
      {!plan && !error && <p className="muted">Working out the plan…</p>}
      {plan && (
        <>
          <div className="plan-scroll">
            <h3>Changes ({formatCount(plan.changes.length)})</h3>
            {plan.changes.length === 0 ? (
              <p className="muted">No changes: the new set will be an exact copy.</p>
            ) : (
              <table className="grid-table compact"><tbody>
                {plan.changes.map((c, i) => (
                  <tr key={i}><td className="change-kind">{c.kind}</td><td>{c.text}</td></tr>
                ))}
              </tbody></table>
            )}
            {plan.errors.length > 0 && (
              <>
                <h3 className="error-text">Cannot be written ({plan.errors.length})</h3>
                <ul className="plain">{plan.errors.map((e, i) => <li key={i} className="error-text">{e}</li>)}</ul>
              </>
            )}
            {plan.warnings.length > 0 && (
              <>
                <h3 className="warn-text">Warnings ({plan.warnings.length})</h3>
                <ul className="plain">{plan.warnings.map((w, i) => <li key={i}>{w}</li>)}</ul>
              </>
            )}
            <h3>Files</h3>
            <p>
              {formatCount(plan.files_total)} files: {formatCount(plan.files_copied)} copied byte for byte,{" "}
              {formatCount(plan.files_renamed)} copied under a new name,{plan.files_imported > 0 ? ` ${formatCount(plan.files_imported)} copied from other sets,` : ""}{" "}
              {formatCount(plan.files_rewritten.length)} new or rewritten.
            </p>
            {plan.files_rewritten.length > 0 && (
              <details>
                <summary>New and rewritten files</summary>
                <ul className="plain mono">{plan.files_rewritten.slice(0, 500).map((f) => <li key={f}>{f}</li>)}</ul>
              </details>
            )}
            <MemoryTable before={plan.memory_before} after={plan.memory_after} />
            <h3>Loading it on the keyboard</h3>
            <p>{plan.load_note}</p>
          </div>
          <label className="field">
            <span>New set folder (must not exist yet; the source set is never changed)</span>
            <span className="field-row">
              <input className="grow mono" value={dest} onChange={(e) => setDest(e.target.value)} disabled={saving} />
              <button type="button" className="button" onClick={browse} disabled={saving}>Browse…</button>
            </span>
          </label>
        </>
      )}
      {error && <p className="error-text">{error}</p>}
      <div className="modal-buttons">
        <button className="button primary" onClick={save} disabled={blocked || saving}>{saving ? "Writing and verifying…" : "Export"}</button>
        <button className="button" onClick={onClose} disabled={saving}>Cancel</button>
      </div>
    </Modal>
  );
}

/** Clean Up: the keyboard's own delete options for samples, unused sounds, and repairs. */
export function CleanupDialog({ handle, summary, onApply, onClose }: {
  handle: number;
  summary: { cleanup: CleanupOptions };
  onApply: (commands: Command[]) => Promise<unknown>;
  onClose: () => void;
}) {
  const [options, setOptions] = useState<CleanupOptions>(summary.cleanup);
  const [effect, setEffect] = useState<string>("");
  const [unused, setUnused] = useState<Row[] | null>(null);
  const [ticked, setTicked] = useState<Set<string>>(new Set());
  const [damage, setDamage] = useState<{ checks: number; addresses: number } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    Promise.all([listItems(handle, "sounds"), listItems(handle, "drum_kits")])
      .then(([a, b]) => setUnused([...a, ...b].filter((r) => r.status === "unused")))
      .catch((e) => setError(errorText(e)));
    listProblems(handle)
      .then((list) => setDamage({ checks: list.filter((p) => p.kind === "check-value").length, addresses: list.filter((p) => p.kind === "pcm-address").length }))
      .catch(() => setDamage({ checks: 0, addresses: 0 }));
  }, [handle]);

  // what the sample options would remove, from the engine's own preview
  useEffect(() => {
    let cancelled = false;
    previewCommand(handle, { type: "cleanup", unlinked: options.unlinked, unassigned: options.unassigned })
      .then((p) => !cancelled && setEffect(p.changes.find((c) => c.kind === "cleanup")?.text ?? (options.unlinked || options.unassigned ? "Nothing to remove: no change to the samples." : "")))
      .catch((e) => !cancelled && setEffect(errorText(e)));
    return () => {
      cancelled = true;
    };
  }, [handle, options.unlinked, options.unassigned]);

  const set = (change: Partial<CleanupOptions>) => setOptions((o) => ({ ...o, ...change }));
  const toggle = (id: string) => setTicked((t) => {
    const next = new Set(t);
    if (!next.delete(id)) next.add(id);
    return next;
  });
  const apply = async () => {
    const was = summary.cleanup;
    const commands: Command[] = [];
    if (ticked.size > 0) commands.push({ type: "delete", items: [...ticked], dependents: true });
    if (options.unlinked !== was.unlinked || options.unassigned !== was.unassigned) commands.push({ type: "cleanup", unlinked: options.unlinked, unassigned: options.unassigned });
    if (options.check_values !== was.check_values || options.sample_addresses !== was.sample_addresses) commands.push({ type: "repair", check_values: options.check_values, sample_addresses: options.sample_addresses });
    if (commands.length === 0) return onClose();
    setBusy(true);
    try {
      await onApply(commands);
      onClose();
    } catch (e) {
      setError(errorText(e));
      setBusy(false);
    }
  };

  return (
    <Modal title="Clean Up" onClose={onClose} wide>
      <div className="plan-scroll">
        <h3>Samples nothing uses</h3>
        <label className="check">
          <input type="checkbox" checked={options.unlinked} onChange={(e) => set({ unlinked: e.target.checked })} />
          <span><strong>Not assigned to any Sound (+Samples/Drum Samples)</strong><br /><span className="muted">Multisamples and drum samples no sound or drum kit uses, with the samples only they used.</span></span>
        </label>
        <label className="check">
          <input type="checkbox" checked={options.unassigned} onChange={(e) => set({ unassigned: e.target.checked })} />
          <span><strong>Not assigned to any Multisample/DrumKit</strong><br /><span className="muted">Samples nothing plays, and audio no sample record names.</span></span>
        </label>
        {effect && <p className="effect">{effect}</p>}

        <h3>Sounds and drum kits nothing selects {unused ? `(${formatCount(unused.length)})` : ""}</h3>
        <p className="muted">
          No style, keyboard set or pad of this set selects these. Tick the ones to delete; their samples go too if nothing else uses them.
          SongBook entries are not checked yet, and a sound you only pick by hand on the keyboard counts as unused here.
        </p>
        {unused && unused.length > 0 && (
          <>
            <p>
              <button type="button" className="button small" onClick={() => setTicked(new Set(unused.map((r) => r.id)))}>Tick all</button>{" "}
              <button type="button" className="button small" onClick={() => setTicked(new Set())}>Untick all</button>{" "}
              <span className="muted">{ticked.size} ticked</span>
            </p>
            <div className="check-list">
              {unused.map((r) => (
                <label key={r.id} className="check-row">
                  <input type="checkbox" checked={ticked.has(r.id)} onChange={() => toggle(r.id)} />
                  <span className="grow">{r.name}</span>
                  <span className="muted">{r.bank} #{r.pos}</span>
                  <span className="muted check-info">{r.info}</span>
                </label>
              ))}
            </div>
          </>
        )}
        {unused && unused.length === 0 && <p>Every sound and drum kit is selected by something.</p>}

        <h3>Repairs</h3>
        <label className="check">
          <input type="checkbox" checked={options.check_values} disabled={!options.check_values && !damage?.checks} onChange={(e) => set({ check_values: e.target.checked })} />
          <span><strong>Correct directory check values</strong> <span className="muted">{damage ? (damage.checks ? `${formatCount(damage.checks)} file(s) have wrong ones; the keyboard stops listing a bank at such an entry` : options.check_values ? "chosen" : "none are wrong") : ""}</span></span>
        </label>
        <label className="check">
          <input type="checkbox" checked={options.sample_addresses} disabled={!options.sample_addresses && !damage?.addresses} onChange={(e) => set({ sample_addresses: e.target.checked })} />
          <span><strong>Correct sample addresses</strong> <span className="muted">{damage ? (damage.addresses ? `${formatCount(damage.addresses)} sample(s) name the wrong PCM file or slot; Load All reports unlinked samples` : options.sample_addresses ? "chosen" : "none are wrong") : ""}</span></span>
        </label>
        <p className="muted">Nothing is written now: these are pending changes like any other. Export as New Set shows the full plan, and each step can be undone.</p>
      </div>
      {error && <p className="error-text">{error}</p>}
      <div className="modal-buttons">
        <button type="button" className="button primary" disabled={busy} onClick={apply}>Apply</button>
        <button type="button" className="button" onClick={onClose}>Cancel</button>
      </div>
    </Modal>
  );
}
