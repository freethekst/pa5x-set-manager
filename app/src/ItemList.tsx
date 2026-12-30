import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Category, Row, formatBytes, formatCount } from "./api";
import { pick } from "./selection";

const ROW = 24; // must match --row in App.css

interface Column {
  key: keyof Row;
  label: string;
  width: string;
  numeric?: boolean;
  text: (r: Row) => string;
}

const text = (key: "name" | "bank" | "info", label: string, width: string): Column => ({
  key, label, width, text: (r) => r[key],
});
const count = (key: "uses" | "used_by", label: string): Column => ({
  key, label, width: "52px", numeric: true, text: (r) => formatCount(r[key]),
});
const pos = (label: string): Column => ({
  key: "pos", label, width: "40px", numeric: true, text: (r) => (r.pos === null ? "" : String(r.pos)),
});
const size = (label: string): Column => ({
  key: "size", label, width: "72px", numeric: true, text: (r) => (r.size ? formatBytes(r.size) : ""),
});

const NAME = text("name", "Name", "minmax(0, 2.2fr)");
const INFO = text("info", "Details", "minmax(0, 1.5fr)");

/** Which columns each category shows. Every list is the same grid; only the columns differ. */
const COLUMNS: Record<Category, Column[]> = {
  styles: [NAME, text("bank", "Bank", "minmax(0, 1fr)"), pos("#"), INFO, size("File size"), count("uses", "Sounds")],
  keyboard_sets: [NAME, text("bank", "Bank", "minmax(0, 1fr)"), pos("#"), INFO, size("File size"), count("uses", "Sounds")],
  pads: [NAME, text("bank", "Bank", "minmax(0, 1fr)"), pos("#"), INFO, size("File size"), count("uses", "Sounds")],
  sounds: [NAME, text("bank", "Bank", "76px"), pos("Slot"), INFO, size("Size"), count("uses", "Uses"), count("used_by", "Used by")],
  drum_kits: [NAME, text("bank", "Bank", "76px"), pos("Slot"), INFO, size("Size"), count("uses", "Uses"), count("used_by", "Used by")],
  multisamples: [NAME, pos("Index"), INFO, size("Memory"), count("used_by", "Used by")],
  drum_samples: [NAME, pos("Index"), INFO, size("Memory"), count("used_by", "Used by")],
  samples: [NAME, text("bank", "PCM file", "64px"), pos("Slot"), INFO, size("Size"), count("used_by", "Used by")],
  songbook: [NAME, text("bank", "Bank", "minmax(0, 1fr)"), pos("#")],
};

export type StatusFilter = "all" | "unused" | "problem";

interface Props {
  category: Category;
  rows: Row[] | null;
  bank: string | null;
  filter: string;
  status: StatusFilter;
  /** The item the details panel shows; the anchor for Shift+click. */
  selectedId: string | null;
  /** Everything selected (Ctrl / Shift add to it). */
  selection: string[];
  /** Bumped when the selection was made elsewhere (a link), so the list scrolls to it. */
  revealToken: number;
  onSelect: (ids: string[], primary: string) => void;
  onMenu: (e: React.MouseEvent, row: Row | null) => void;
  /** Enter or a double click: show the item's details. */
  onOpen: () => void;
  emptyText: string;
}

export function ItemList({ category, rows, bank, filter, status, selectedId, selection, revealToken, onSelect, onMenu, onOpen, emptyText }: Props) {
  const columns = COLUMNS[category];
  const [sort, setSort] = useState<{ key: keyof Row; dir: 1 | -1 } | null>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [height, setHeight] = useState(400);
  const viewport = useRef<HTMLDivElement>(null);

  useEffect(() => setSort(null), [category]);

  const visible = useMemo(() => {
    if (!rows) return [];
    const needle = filter.trim().toLowerCase();
    let out = rows.filter(
      (r) =>
        (bank === null || r.bank === bank) &&
        (status === "all" || r.status === status) &&
        (needle === "" || r.name.toLowerCase().includes(needle) || r.info.toLowerCase().includes(needle)),
    );
    if (sort) {
      const { key, dir } = sort;
      out = [...out].sort((a, b) => {
        const [x, y] = [a[key], b[key]];
        const c = typeof x === "number" && typeof y === "number"
          ? x - y
          : String(x ?? "").localeCompare(String(y ?? ""), undefined, { numeric: true, sensitivity: "base" });
        return c * dir;
      });
    }
    return out;
  }, [rows, bank, filter, status, sort]);

  useLayoutEffect(() => {
    const el = viewport.current;
    if (!el) return;
    const observer = new ResizeObserver(() => setHeight(el.clientHeight));
    observer.observe(el);
    setHeight(el.clientHeight);
    return () => observer.disconnect();
  }, []);

  // bring a selection made through a link into view
  useEffect(() => {
    const el = viewport.current;
    const i = visible.findIndex((r) => r.id === selectedId);
    if (!el || i < 0) return;
    const top = i * ROW;
    if (top < el.scrollTop || top + ROW > el.scrollTop + el.clientHeight - ROW) {
      el.scrollTop = Math.max(0, top - Math.floor(el.clientHeight / 2));
      setScrollTop(el.scrollTop); // don't wait for the scroll event to draw the rows there
    }
  }, [revealToken, visible.length > 0]); // eslint-disable-line react-hooks/exhaustive-deps

  const selected = useMemo(() => new Set(selection), [selection]);
  const first = Math.max(0, Math.floor(scrollTop / ROW) - 8);
  const last = Math.min(visible.length, Math.ceil((scrollTop + height) / ROW) + 8);
  const template = `18px ${columns.map((c) => c.width).join(" ")}`;

  const move = (delta: number) => {
    if (visible.length === 0) return;
    const at = visible.findIndex((r) => r.id === selectedId);
    const next = Math.min(visible.length - 1, Math.max(0, at < 0 ? 0 : at + delta));
    onSelect([visible[next].id], visible[next].id);
    const el = viewport.current;
    if (el) {
      const top = next * ROW;
      if (top < el.scrollTop) el.scrollTop = top;
      else if (top + ROW > el.scrollTop + el.clientHeight - ROW) el.scrollTop = top + 2 * ROW - el.clientHeight;
    }
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    const page = Math.max(1, Math.floor(height / ROW) - 1);
    const step: Record<string, number> = {
      ArrowDown: 1, ArrowUp: -1, PageDown: page, PageUp: -page, Home: -visible.length, End: visible.length,
    };
    if (e.key === "Enter") onOpen();
    else if (e.ctrlKey && e.key.toLowerCase() === "a" && visible.length) {
      e.preventDefault();
      onSelect(visible.map((v) => v.id), selectedId ?? visible[0].id);
    } else if (e.key in step) {
      e.preventDefault();
      move(step[e.key]);
    }
  };

  const toggleSort = (key: keyof Row) =>
    setSort((s) => (s?.key !== key ? { key, dir: 1 } : s.dir === 1 ? { key, dir: -1 } : null));

  return (
    <div className="list" role="grid" aria-rowcount={visible.length} aria-label="Items">
      <div
        className="list-viewport"
        ref={viewport}
        tabIndex={0}
        onKeyDown={onKeyDown}
        onScroll={(e) => setScrollTop(e.currentTarget.scrollTop)}
      >
        <div className="list-inner">
          <div className="list-header" role="row" style={{ gridTemplateColumns: template }}>
            <span role="columnheader" aria-label="Status" />
            {columns.map((c) => (
              <button
                key={c.key}
                role="columnheader"
                className={c.numeric ? "col-head num" : "col-head"}
                aria-sort={sort?.key === c.key ? (sort.dir === 1 ? "ascending" : "descending") : "none"}
                title={`Sort by ${c.label.toLowerCase()}`}
                onClick={() => toggleSort(c.key)}
              >
                {c.label}
                {sort?.key === c.key && <span className="sort-mark">{sort.dir === 1 ? "▲" : "▼"}</span>}
              </button>
            ))}
          </div>
        {rows === null ? (
          <div className="list-empty">Loading…</div>
        ) : visible.length === 0 ? (
          <div className="list-empty">{rows.length === 0 ? emptyText : "Nothing matches the filter."}</div>
        ) : (
          <div style={{ height: visible.length * ROW, position: "relative" }}>
            {visible.slice(first, last).map((r, i) => (
              <div
                key={r.id}
                role="row"
                aria-selected={selected.has(r.id)}
                className={selected.has(r.id) ? "row selected" : "row"}
                style={{ top: (first + i) * ROW, gridTemplateColumns: template }}
                onMouseDown={(e) => e.button === 0 && onSelect(pick(visible.map((v) => v.id), selection, selectedId, r.id, e), r.id)}
                onDoubleClick={onOpen}
                onContextMenu={(e) => {
                  if (!selected.has(r.id)) onSelect([r.id], r.id);
                  onMenu(e, r);
                }}
              >
                <span
                  className={`mark ${r.status}`}
                  title={r.status === "problem" ? "Has problems" : r.status === "unused" ? "Nothing uses this" : r.status === "locked" ? "Encrypted MG content, kept exactly as it is" : undefined}
                  aria-label={r.status || undefined}
                >
                  {r.status === "problem" ? "!" : r.status === "unused" ? "○" : r.status === "locked" ? "MG" : ""}
                </span>
                {columns.map((c) => (
                  <span key={c.key} role="gridcell" className={c.numeric ? "cell num" : "cell"} title={c.numeric ? undefined : c.text(r)}>
                    {c.text(r)}
                  </span>
                ))}
              </div>
            ))}
          </div>
        )}
        </div>
      </div>
      <div className="list-footer">
        {rows ? `${formatCount(visible.length)} of ${formatCount(rows.length)} items` : ""}
      </div>
    </div>
  );
}
