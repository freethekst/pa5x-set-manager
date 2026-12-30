import { useMemo, useRef } from "react";
import { BankInfo, Category, Row, isSoundCategory } from "./api";
import { Arrow, ToolIcon, TypeIcon } from "./Icons";
import { pick } from "./selection";

/** How tiles are drawn: name only; like Windows Explorer's Tiles view (icon and two lines); like push buttons. */
export type TileLook = "plain" | "explorer" | "buttons";
export const TILE_LOOKS: { key: TileLook; label: string }[] = [
  { key: "plain", label: "Simple" },
  { key: "explorer", label: "Explorer tiles" },
  { key: "buttons", label: "Buttons" },
];

/** The keyboard shows 12 items per page: 2 columns of 6, filled down the left column first. */
export const PER_PAGE = 12;
const ROWS = 6;
export const SOUND_SLOTS = 128;

/** What is being dragged, and where the pointer is. Owned by the app shell. */
export interface DragState {
  side: number;
  category: Category;
  ids: string[];
  label: string;
  x: number;
  y: number;
  /** The pointer has moved far enough to be a drag rather than a click. */
  active: boolean;
  copy: boolean;
  /** `data-key` of the drop target under the pointer. */
  over: string | null;
  /** The bank the items are dragged out of (display name); a whole bank when `whole`. */
  bank: string | null;
  whole: boolean;
}

/** The items of a bank as the cells of its pages: files by position, sounds by slot. */
export function bankCells(category: Category, rows: Row[] | null, bank: BankInfo | null): (Row | null)[] {
  if (!rows || !bank) return [];
  const mine = rows.filter((r) => r.bank === bank.name);
  if (!isSoundCategory(category)) return mine;
  const cells: (Row | null)[] = new Array(SOUND_SLOTS).fill(null);
  for (const r of mine) if (r.pos !== null && r.pos < SOUND_SLOTS && !cells[r.pos]) cells[r.pos] = r;
  return cells;
}

/** Pages a bank needs. A file bank always has room for one more item at the end. */
export function pageCount(category: Category, cells: (Row | null)[]): number {
  const n = isSoundCategory(category) ? SOUND_SLOTS : cells.length + 1;
  return Math.max(1, Math.ceil(n / PER_PAGE));
}

// ------------------------------------------------------------------ pages

/** Page buttons under the tiles. Hovering one while dragging turns to that page. */
export function PageBar({ side, page, pages, drag, onPage }: { side: number; page: number; pages: number; drag: DragState | null; onPage: (n: number) => void }) {
  const over = (key: string) => (drag?.active && drag.over === key ? " drop" : "");
  const arrow = (dir: "left" | "right", to: number, label: string) => {
    const key = `page:${side}:${dir}:${page}`;
    const off = to < 0 || to >= pages;
    return (
      <button className={`page arrow${over(key)}`} disabled={off} data-drop={off ? undefined : "page"} data-key={key} onClick={() => onPage(to)} aria-label={label} title={label}>
        <Arrow dir={dir} />
      </button>
    );
  };
  return (
    <div className="pagebar" aria-label="Pages">
      <span className="pagebar-label">Page</span>
      {arrow("left", page - 1, "Previous page")}
      {Array.from({ length: pages }, (_, n) => {
        const key = `page:${side}:${n}`;
        return (
          <button key={n} className={`page${n === page ? " selected" : ""}${over(key)}`} data-drop="page" data-key={key} aria-current={n === page ? "page" : undefined} onClick={() => onPage(n)}>
            {n + 1}
          </button>
        );
      })}
      {arrow("right", page + 1, "Next page")}
    </div>
  );
}

// ------------------------------------------------------------------ tiles

interface TilesProps {
  side: number;
  category: Category;
  bank: BankInfo;
  cells: (Row | null)[];
  page: number;
  selection: string[];
  selectedId: string | null;
  drag: DragState | null;
  onPage: (page: number) => void;
  onSelect: (ids: string[], primary: string) => void;
  onPress: (e: React.MouseEvent, id: string, ids: string[], label: string, bank: string | null) => void;
  onDetails: () => void;
  onMenu: (e: React.MouseEvent, row: Row | null) => void;
  look: TileLook;
}

/** One page of a bank: 12 tiles in keyboard order, each with its position and name. */
export function Tiles(p: TilesProps) {
  const { category, bank, side, drag, cells } = p;
  const sound = isSoundCategory(category);
  const grid = useRef<HTMLDivElement>(null);
  const order = useMemo(() => cells.filter((c): c is Row => c !== null).map((c) => c.id), [cells]);
  const selected = useMemo(() => new Set(p.selection), [p.selection]);
  const dragging = drag?.active ? drag : null;
  const sameType = dragging && dragging.category === category;

  const press = (e: React.MouseEvent, row: Row) => {
    if (e.button !== 0) return;
    grid.current?.focus();
    // pressing an item that is already selected keeps the selection, so the whole group can be dragged
    const keep = selected.has(row.id) && !e.ctrlKey && !e.shiftKey && !e.metaKey;
    const ids = keep ? order.filter((id) => selected.has(id)) : pick(order, p.selection, p.selectedId, row.id, e);
    if (!keep) p.onSelect(ids, row.id);
    const group = ids.includes(row.id) ? ids : [row.id];
    p.onPress(e, row.id, group, group.length === 1 ? row.name : `${group.length} items`, bank.name);
  };

  /** Arrow keys walk the tiles as they are laid out: up / down within a column, left / right across columns and pages. */
  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.ctrlKey && e.key.toLowerCase() === "a") {
      e.preventDefault();
      if (order.length) p.onSelect(order, p.selectedId && order.includes(p.selectedId) ? p.selectedId : order[0]);
      return;
    }
    if (e.key === "Enter") return p.onDetails();
    const step = { ArrowUp: -1, ArrowDown: 1, ArrowLeft: -ROWS, ArrowRight: ROWS, PageUp: -PER_PAGE, PageDown: PER_PAGE }[e.key];
    const at = cells.findIndex((c) => c !== null && c.id === p.selectedId);
    let to = -1;
    if (e.key === "Home") to = cells.findIndex((c) => c !== null);
    else if (e.key === "End") to = cells.reduce((last, c, i) => (c !== null ? i : last), -1);
    else if (step === undefined) return;
    else if (at < 0) to = cells.findIndex((c, i) => c !== null && i >= p.page * PER_PAGE);
    else {
      // the cell that far away, or the nearest item beyond it (empty sound slots can't be selected)
      const dir = Math.sign(step);
      for (let i = at + step; i >= 0 && i < cells.length; i += dir) {
        if (cells[i]) {
          to = i;
          break;
        }
      }
    }
    e.preventDefault();
    const row = to >= 0 ? cells[to] : null;
    if (!row) return;
    p.onSelect(e.shiftKey ? pick(order, p.selection, p.selectedId, row.id, { ctrlKey: false, shiftKey: true }) : [row.id], row.id);
    if (Math.floor(to / PER_PAGE) !== p.page) p.onPage(Math.floor(to / PER_PAGE));
  };

  return (
    <div
      ref={grid}
      className={`tiles look-${p.look}`}
      role="listbox"
      aria-multiselectable
      aria-label={`${bank.name}, page ${p.page + 1}`}
      tabIndex={0}
      onKeyDown={onKeyDown}
      onContextMenu={(e) => e.target === e.currentTarget && p.onMenu(e, null)}
    >
      {Array.from({ length: PER_PAGE }, (_, i) => {
        const pos = p.page * PER_PAGE + i;
        if (sound && pos >= SOUND_SLOTS) return <div key={i} className="tile void" />;
        const row = cells[pos] ?? null;
        const key = `cell:${side}:${pos}`;
        const over = sameType && drag?.over === key;
        const common = {
          "data-drop": "cell", "data-key": key, "data-side": side, "data-pos": pos,
          "data-bank": bank.name, "data-folder": bank.folder,
        };
        // sound slots count from 0, as the keyboard's program numbers; other items from 1
        const number = sound ? pos : pos + 1;
        if (!row) {
          return (
            <div key={i} className={`tile empty${over ? " drop" : ""}`} {...common} onContextMenu={(e) => p.onMenu(e, null)}>
              {sound && <span className="tile-pos">{number}</span>}
              {sound && <span className="tile-icon" />}
              {sound && (
                <span className="tile-text">
                  <span className="tile-name">Empty</span>
                  <span className="tile-where">Slot {pos}</span>
                </span>
              )}
            </div>
          );
        }
        const isSelected = selected.has(row.id);
        const moving = dragging && dragging.ids.includes(row.id) && dragging.side === side;
        const midi = sound && bank.midi ? ` · Bank Select ${bank.midi[0]}.${bank.midi[1]}, Program ${pos}` : "";
        return (
          <div
            key={i}
            role="option"
            aria-selected={isSelected}
            className={`tile${isSelected ? " selected" : ""}${over ? " drop" : ""}${moving ? " moving" : ""}`}
            title={`${row.name}${midi}${row.info ? `\n${row.info}` : ""}`}
            {...common}
            onMouseDown={(e) => press(e, row)}
            onDoubleClick={p.onDetails}
            onContextMenu={(e) => {
              grid.current?.focus();
              if (!isSelected) p.onSelect([row.id], row.id);
              p.onMenu(e, row);
            }}
          >
            <span className="tile-pos">{number}</span>
            <span className="tile-icon"><TypeIcon category={category} /></span>
            <span className="tile-text">
              <span className="tile-name">{row.name}</span>
              {row.info && <span className="tile-info">{row.info}</span>}
              <span className="tile-where">{sound ? `Slot ${pos}${bank.midi ? `  ·  ${bank.midi[0]}.${bank.midi[1]}.${pos}` : ""}` : `Position ${pos + 1}`}</span>
            </span>
            {row.status === "locked" && <span className="tile-lock" title="Encrypted MG content: kept exactly as it is. It can't be moved, renamed, deleted or copied."><ToolIcon name="lock" /></span>}
            {row.status === "problem" && <span className="tile-warn" title="Has problems: see the details panel"><ToolIcon name="warn" /></span>}
          </div>
        );
      })}
    </div>
  );
}
