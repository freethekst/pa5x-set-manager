import { useEffect, useMemo, useState } from "react";
import {
  BankInfo, Category, CategoryInfo, Opened, Row, errorText, formatCount, hasTileView, isFileCategory, isSoundCategory, listItems,
} from "./api";
import { ToolIcon, TypeIcon } from "./Icons";
import { ItemList, StatusFilter } from "./ItemList";
import { Menu, MenuItem, MenuState } from "./Menu";
import { DragState, PER_PAGE, PageBar, TileLook, Tiles, bankCells, pageCount } from "./TileView";

/** Where the user is inside one type: each type remembers its own bank and page. */
export interface Position {
  bank: string | null;
  page: number;
}

/** One open set and where the user is in it. */
export interface PaneState extends Opened {
  category: Category;
  view: "tile" | "list";
  positions: Partial<Record<Category, Position>>;
  /** Everything selected; `selectedId` is the one the details panel shows. */
  selection: string[];
  selectedId: string | null;
  /** Bumped when the selection was made elsewhere (a link, Find), so the view goes to it. */
  revealToken: number;
  /** Bumped after every edit, so lists and details are read again. */
  version: number;
  /** A set started with New Set: it is not on disk until it is exported. */
  isNew?: boolean;
  /** The work file this work is saved in, if it has one; changes are then saved as they are made. */
  workPath?: string;
  /** `version` at the last save of the work. */
  savedVersion?: number;
}

/** The five types the keyboard has Select windows for, as the buttons on the left. */
export const MAIN_TYPES: { key: Category; label: string; one: string }[] = [
  { key: "styles", label: "Styles", one: "style" },
  { key: "keyboard_sets", label: "Keyboard sets", one: "keyboard set" },
  { key: "pads", label: "Pads", one: "pad" },
  { key: "sounds", label: "Sounds", one: "sound" },
  { key: "drum_kits", label: "Drum kits", one: "drum kit" },
];
/** The other types, under View. */
export const OTHER_TYPES: { key: Category; label: string }[] = [
  { key: "multisamples", label: "Multisamples" },
  { key: "drum_samples", label: "Drum samples" },
  { key: "samples", label: "Samples" },
  { key: "songbook", label: "SongBook" },
];
const typeLabel = (c: Category) => [...MAIN_TYPES, ...OTHER_TYPES].find((t) => t.key === c)?.label ?? c;

/** The bank a set shows for its current type: the one chosen, or the first that holds something. */
export function currentBank(state: PaneState, info?: CategoryInfo): BankInfo | null {
  const cat = info ?? state.summary.categories.find((c) => c.key === state.category);
  if (!cat || cat.banks.length === 0) return null;
  const chosen = state.positions[state.category]?.bank;
  return cat.banks.find((b) => b.name === chosen) ?? cat.banks.find((b) => b.count > 0) ?? cat.banks[0];
}

interface Props {
  side: number;
  title: string;
  state: PaneState | null;
  /** The browser clicked last (marked only when there are two). */
  active: boolean;
  busy: boolean;
  drag: DragState | null;
  /** How tiles are drawn (View, Tile style). */
  tileLook: TileLook;
  onActivate: () => void;
  onOpen: () => void;
  onClose: () => void;
  onChange: (change: Partial<PaneState>) => void;
  onSelect: (ids: string[], primary: string) => void;
  onPress: (e: React.MouseEvent, id: string, ids: string[], label: string, bank: string | null) => void;
  onNew: () => void;
  /** Sets opened lately, newest first. */
  recent: string[];
  onOpenPath: (path: string) => void;
  onRename: (id: string) => void;
  onNumbering: (bank: BankInfo) => void;
  /** Ask for a name: for a new bank of this type (`bank` null), or to rename one. */
  onBankName: (category: Category, bank: BankInfo | null) => void;
  onDeleteBank: (bank: BankInfo) => void;
  onDetails: () => void;
  /** Delete the selection; with `dependents`, what only it used goes too. */
  onDelete: (dependents: boolean) => void;
  /** This browser shows the set items are copied from: nothing in it can be changed. */
  source?: {
    /** Name of the set the items go to, if one is open. */
    target: string | null;
    /** Copy items of the current type into your set; `whole` = the whole bank `bank`. */
    onCopy: (ids: string[], bank: string | null, whole: boolean) => void;
  };
}

export function Pane(p: Props) {
  const { state, side } = p;
  const [rows, setRows] = useState<Partial<Record<Category, { version: number; list: Row[] }>>>({});
  const [filter, setFilter] = useState("");
  const [status, setStatus] = useState<StatusFilter>("all");
  const [error, setError] = useState<string | null>(null);
  const [menu, setMenu] = useState<MenuState | null>(null);

  const handle = state?.handle;
  const category = state?.category;
  const version = state?.version;

  useEffect(() => setRows({}), [handle]);
  useEffect(() => {
    setFilter("");
    setStatus("all");
  }, [handle, category]);

  // read the current type's items; keep showing the old ones until the new ones arrive
  const loaded = category ? rows[category] : undefined;
  useEffect(() => {
    if (handle === undefined || category === undefined || version === undefined || loaded?.version === version) return;
    let cancelled = false;
    setError(null);
    listItems(handle, category)
      .then((list) => !cancelled && setRows((r) => ({ ...r, [category]: { version, list } })))
      .catch((e) => !cancelled && setError(errorText(e)));
    return () => {
      cancelled = true;
    };
  }, [handle, category, version, loaded?.version]);

  const list = loaded?.list ?? null;
  const info = state?.summary.categories.find((c) => c.key === state.category);
  const bank = state && info ? currentBank(state, info) : null;
  const cells = useMemo(() => (category ? bankCells(category, list, bank) : []), [category, list, bank]);
  const position = (state && state.positions[state.category]) || { bank: null, page: 0 };

  const setPosition = (change: Partial<Position>) =>
    state && p.onChange({ positions: { ...state.positions, [state.category]: { ...position, ...change } } });

  /** Show the bank and page the selected item is on. */
  const locate = () => {
    if (!state || !list || !info || !state.selectedId) return;
    const row = list.find((r) => r.id === state.selectedId);
    const home = row && info.banks.find((b) => b.name === row.bank);
    if (!row || !home) return;
    const at = bankCells(state.category, list, home).findIndex((c) => c?.id === row.id);
    setPosition({ bank: home.name, page: Math.max(0, Math.floor(at / PER_PAGE)) });
  };
  // a selection made through a link, Find or an edit: go to it once its list is here
  const revealToken = state?.revealToken;
  useEffect(() => {
    if (revealToken) locate();
  }, [revealToken, list]); // eslint-disable-line react-hooks/exhaustive-deps

  const paneClass = `pane${p.active ? " active" : ""}${p.source ? " source" : ""}`;
  const frame = (body: React.ReactNode) => (
    <section className={paneClass} aria-label={p.title} data-side={side} onMouseDown={p.onActivate}>
      {p.source && (
        <div className="window-title">
          <ToolIcon name="copyFrom" />
          <span className="window-name">Copy from: <strong>{state ? state.summary.name : "…"}</strong></span>
          <span className="spacer" />
          {state && (
            <>
              <button className="button primary" disabled={!p.source.target || state.selection.length === 0 || !bank} onClick={() => p.source?.onCopy(state.selection, bank?.name ?? null, false)} title="Copy the selected items into your set, with the sounds and samples they need. You can also drag them across.">
                Copy selected{state.selection.length > 1 ? ` (${state.selection.length})` : ""}
              </button>
              <button className="button" disabled={!p.source.target || !bank || bank.count === 0 || !list} onClick={() => list && bank && p.source?.onCopy(list.filter((r) => r.bank === bank.name).map((r) => r.id), bank.name, true)} title="Copy every item of this bank into your set">
                Copy bank
              </button>
              <button className="button" onClick={p.onOpen} title="Copy from a different set">Other set…</button>
            </>
          )}
          <button className="window-close" onClick={p.onClose} aria-label="Close" title="Close this window"><ToolIcon name="close" /></button>
        </div>
      )}
      {body}
      {menu && <Menu menu={menu} onClose={() => setMenu(null)} />}
    </section>
  );

  if (!state || !info) {
    return frame(
      <div className="pane-empty">
        {p.busy ? (
          <p>Opening…</p>
        ) : (
          <>
            <h2>Start</h2>
            <div className="start-buttons">
              <button className="button large" onClick={p.onOpen}><ToolIcon name="open" />Open set…</button>
              <button className="button large" onClick={p.onNew}><ToolIcon name="new" />New set</button>
            </div>
            {p.recent.length > 0 && (
              <div className="recent">
                <h3>Recent</h3>
                {p.recent.map((path) => (
                  <button key={path} className="recent-row" onClick={() => p.onOpenPath(path)} title={path}>
                    <strong>{path.replace(/[\\/]+$/, "").split(/[\\/]/).pop()}</strong>
                    <span>{path}</span>
                  </button>
                ))}
              </div>
            )}
          </>
        )}
      </div>,
    );
  }

  const readOnly = !!p.source;
  const banked = hasTileView(state.category);
  const editable = isFileCategory(state.category) && !readOnly;
  const searching = filter.trim() !== "";
  const tile = banked && state.view === "tile" && !searching;
  const pages = pageCount(state.category, cells);
  const page = Math.min(position.page, pages - 1);
  const numbered = bank ? state.summary.numbering[bank.folder] : undefined;
  const one = MAIN_TYPES.find((t) => t.key === state.category)?.one ?? "item";
  const sameType = p.drag?.active && p.drag.category === state.category;

  const popup = (e: React.MouseEvent, items: MenuItem[]) => {
    e.preventDefault();
    setMenu({ x: e.clientX, y: e.clientY, items });
  };
  const itemMenu = (e: React.MouseEvent, row: Row | null) => {
    const items: MenuItem[] = [];
    if (row) {
      const many = state.selection.length > 1 && state.selection.includes(row.id);
      items.push({ label: "Details", shortcut: "Enter", onClick: p.onDetails });
      if (readOnly) {
        items.push({ label: p.source?.target ? `Copy to ${p.source.target}` : "Copy to your set", disabled: !p.source?.target, onClick: () => p.source?.onCopy(state.selection, bank?.name ?? null, false) });
      } else {
        if (editable) items.push({ label: "Rename…", shortcut: "F2", disabled: many, onClick: () => p.onRename(row.id) });
        if (banked) {
          items.push("separator");
          items.push({ label: "Delete", shortcut: "Del", onClick: () => p.onDelete(false) });
          items.push({ label: editable ? "Delete with the sounds and samples only it uses" : "Delete with the samples only it uses", shortcut: "Shift+Del", onClick: () => p.onDelete(true) });
        }
      }
      items.push("separator");
    }
    if (bank && cells.length) {
      items.push({
        label: "Select all in this bank", shortcut: "Ctrl+A",
        onClick: () => {
          const ids = cells.filter((c): c is Row => c !== null).map((c) => c.id);
          if (ids.length) p.onSelect(ids, ids[0]);
        },
      });
    }
    items.push({ label: "Tiles", checked: tile, disabled: !banked, onClick: () => p.onChange({ view: "tile" }) });
    items.push({ label: "Details", checked: !tile, onClick: () => p.onChange({ view: "list" }) });
    popup(e, items);
  };
  const bankMenu = (e: React.MouseEvent, b: BankInfo) =>
    popup(e, [
      { label: "Open", onClick: () => setPosition({ bank: b.name, page: 0 }) },
      ...(readOnly && list
        ? ([{ label: p.source?.target ? `Copy this bank to ${p.source.target}` : "Copy this bank to your set", disabled: !p.source?.target || b.count === 0, onClick: () => p.source?.onCopy(list.filter((r) => r.bank === b.name).map((r) => r.id), b.name, true) }] as MenuItem[])
        : []),
      ...(editable
        ? ([
            "separator",
            { label: state.summary.numbering[b.folder] ? "Numbering… (on)" : "Numbering…", disabled: !b.folder, onClick: () => p.onNumbering(b) },
            { label: "New bank…", onClick: () => p.onBankName(state.category, null) },
            { label: "Rename bank…", disabled: !b.folder, onClick: () => p.onBankName(state.category, b) },
            { label: b.count > 0 ? "Delete bank (not empty)" : "Delete bank", disabled: !b.folder || b.count > 0, onClick: () => p.onDeleteBank(b) },
          ] as MenuItem[])
        : []),
    ]);

  const typeCount = (key: Category) => state.summary.categories.find((c) => c.key === key)?.count ?? 0;
  const other = OTHER_TYPES.find((t) => t.key === state.category);

  return frame(
    <div className="browser">
      {/* left: what to look at */}
      <nav className="side" aria-label="Types and banks">
        <div className="types" role="tablist" aria-label="Type">
          {MAIN_TYPES.map((t) => (
            <button key={t.key} role="tab" aria-selected={t.key === state.category} className={`type${t.key === state.category ? " selected" : ""}`} onClick={() => p.onChange({ category: t.key })}>
              <TypeIcon category={t.key} />
              <span>{t.label}</span>
              <span className="count">{formatCount(typeCount(t.key))}</span>
            </button>
          ))}
          {other && (
            <button role="tab" aria-selected className="type selected">
              <TypeIcon category={other.key} />
              <span>{other.label}</span>
              <span className="count">{formatCount(typeCount(other.key))}</span>
            </button>
          )}
        </div>
        {info.banks.length > 0 && (
          <div className={`banks${sameType && p.drag?.over === `banks:${side}` ? " drop" : ""}`} data-drop="banks" data-key={`banks:${side}`} data-side={side}>
            <div className="side-heading">{isSoundCategory(state.category) ? "Sound banks" : "Banks"} ({info.banks.length})</div>
            <div className="bank-list" role="listbox" aria-label="Banks">
              {info.banks.map((b) => {
                const key = `folder:${side}:${b.name}`;
                const current = bank?.name === b.name;
                return (
                  <button
                    key={b.name}
                    role="option"
                    aria-selected={current}
                    className={`bank${current ? " selected" : ""}${sameType && p.drag?.over === key ? " drop" : ""}`}
                    data-drop="folder"
                    data-key={key}
                    data-side={side}
                    data-bank={b.name}
                    data-folder={b.folder}
                    title={`${b.name}: ${formatCount(b.count)} item${b.count === 1 ? "" : "s"}${state.summary.numbering[b.folder] ? ", names numbered by position" : ""}`}
                    onClick={() => setPosition({ bank: b.name, page: 0 })}
                    onMouseDown={(e) => {
                      // in the set you copy from, a whole bank can be dragged across
                      const ids = (list ?? []).filter((r) => r.bank === b.name).map((r) => r.id);
                      if (readOnly && e.button === 0 && ids.length > 0) p.onPress(e, "", ids, `Bank ${b.name} (${ids.length})`, b.name);
                    }}
                    onContextMenu={(e) => bankMenu(e, b)}
                  >
                    <span className="bank-name">{b.name || "(no bank)"}</span>
                    <span className="count">{formatCount(b.count)}</span>
                  </button>
                );
              })}
            </div>
            {editable && (
              <button className="side-link" onClick={() => p.onBankName(state.category, null)}>
                <ToolIcon name="folderPlus" />New bank
              </button>
            )}
          </div>
        )}
      </nav>

      {/* right: the items */}
      <div className="main">
        <div className="main-head">
          <div className="main-title">
            <h2>{searching ? `Search: ${filter.trim()}` : bank ? bank.name || "(no bank)" : typeLabel(state.category)}</h2>
            <span className="muted">
              {searching ? `${typeLabel(state.category)} in every bank` : bank ? `${formatCount(bank.count)} ${bank.count === 1 ? one : `${one}s`}` : `${formatCount(info.count)} items`}
              {numbered && !searching ? ", numbered" : ""}
            </span>
          </div>
          <label className="searchbox">
            <ToolIcon name="search" />
            <input type="search" placeholder={`Search ${typeLabel(state.category).toLowerCase()}`} aria-label={`Search ${typeLabel(state.category).toLowerCase()} by name`} value={filter} onChange={(e) => setFilter(e.target.value)} />
          </label>
          {!tile && (
            <select className="select" aria-label="Show" value={status} onChange={(e) => setStatus(e.target.value as StatusFilter)}>
              <option value="all">All</option>
              <option value="unused">Unused</option>
              <option value="problem">With problems</option>
            </select>
          )}
          <div className="segmented" role="group" aria-label="View">
            <button aria-pressed={state.view === "tile" && banked} disabled={!banked} onClick={() => p.onChange({ view: "tile" })} title="Tiles: pages of 12, as on the keyboard">Tiles</button>
            <button aria-pressed={state.view === "list" || !banked} onClick={() => p.onChange({ view: "list" })} title="Details: one row per item, with columns">Details</button>
          </div>
        </div>

        <div className="main-body">
          {error ? (
            <div className="empty-note error-text">{error}</div>
          ) : list === null ? (
            <div className="empty-note">Loading…</div>
          ) : banked && !bank ? (
            <div className={`empty-note${sameType && p.drag?.over === `banks:${side}:grid` ? " drop" : ""}`} data-drop="banks" data-key={`banks:${side}:grid`} data-side={side}>
              <p>This set has no {typeLabel(state.category).toLowerCase()} yet.</p>
              {editable && <button className="button" onClick={() => p.onBankName(state.category, null)}>New bank…</button>}
              {!readOnly && <p className="muted">Or copy them in from another set: Copy from set on the toolbar.</p>}
            </div>
          ) : tile && bank ? (
            <Tiles
              side={side}
              category={state.category}
              bank={bank}
              cells={cells}
              page={page}
              selection={state.selection}
              selectedId={state.selectedId}
              drag={p.drag}
              onPage={(n) => setPosition({ page: n })}
              onSelect={p.onSelect}
              onPress={p.onPress}
              onDetails={p.onDetails}
              onMenu={itemMenu}
              look={p.tileLook}
            />
          ) : (
            <ItemList
              category={state.category}
              rows={list}
              bank={searching ? null : bank?.name ?? null}
              filter={filter}
              status={status}
              selectedId={state.selectedId}
              selection={state.selection}
              revealToken={state.revealToken}
              onSelect={p.onSelect}
              onMenu={itemMenu}
              onOpen={p.onDetails}
              emptyText={`No ${typeLabel(state.category).toLowerCase()} here.`}
            />
          )}
        </div>

        {tile && bank && <PageBar side={side} page={page} pages={pages} drag={p.drag} onPage={(n) => setPosition({ page: n })} />}
      </div>
    </div>,
  );
}
