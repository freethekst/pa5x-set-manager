// The UI's only door to the engine: open / close a set and make named calls on it.
// In the desktop app these are Tauri commands. In a plain browser (`npm run dev`) they go to the
// preview bridge instead (`pa5x serve`), which answers the same calls.

import { invoke, isTauri } from "@tauri-apps/api/core";

export type Category =
  | "styles"
  | "keyboard_sets"
  | "pads"
  | "sounds"
  | "drum_kits"
  | "multisamples"
  | "drum_samples"
  | "samples"
  | "songbook";

export interface BankInfo {
  name: string;
  count: number;
  /** Styles, keyboard sets, pads: the bank's folder in the set, e.g. `STYLE/ARMANI`. */
  folder: string;
  /** Sound banks: Bank Select [MSB, LSB]. */
  midi: [number, number] | null;
}
export interface CategoryInfo { key: Category; label: string; count: number; banks: BankInfo[] }
export interface Meter { key: string; label: string; used: number; max: number | null; bytes: boolean }
export interface Numbering { width: number; separator: "space" | "dash" | "dot" }
export interface History { undo: string | null; redo: string | null; dirty: boolean; steps: number }

export interface Summary {
  root: string;
  name: string;
  model: string;
  files: number;
  categories: CategoryInfo[];
  memory: Meter[];
  errors: number;
  warnings: number;
  infos: number;
  silent_empty_refs: number;
  build_stamp: string | null;
  /** Bank folder → numbering, for banks that number names by position. */
  numbering: Record<string, Numbering>;
  /** What Save As tidies up: the keyboard's two delete options, and the repairs. */
  cleanup: CleanupOptions;
  history: History;
}

export interface CleanupOptions { unlinked: boolean; unassigned: boolean; check_values: boolean; sample_addresses: boolean }

export interface Timings {
  walk_ms: number;
  cache_load_ms: number;
  scan_ms: number;
  cache_save_ms: number;
  build_ms: number;
  total_ms: number;
  files: number;
  scanned: number;
  from_cache: number;
}

export interface Opened { handle: number; summary: Summary; timings: Timings }

export interface Row {
  id: string;
  name: string;
  bank: string;
  pos: number | null;
  size: number;
  info: string;
  uses: number;
  used_by: number;
  /** `locked`: encrypted MG content, kept exactly as it is. */
  status: "" | "unused" | "problem" | "locked";
}

export interface Link { id: string | null; kind: string; label: string; note: string; sounding: boolean }

export interface PartRow {
  group: string;
  name: string;
  sound: string;
  sound_id: string | null;
  notes: number;
  muted: boolean;
  sounding: boolean;
  target: "user" | "factory" | "empty" | "none";
}

export interface Problem {
  severity: "error" | "warning" | "info";
  kind: string;
  item: string | null;
  item_label: string | null;
  file: string | null;
  message: string;
}

export interface Details {
  id: string;
  kind: string;
  category: Category;
  bank: string;
  title: string;
  props: { label: string; value: string }[];
  memory: { samples: number; sample_bytes: number; preload_bytes: number } | null;
  uses: Link[];
  used_by: Link[];
  parts: PartRow[];
  problems: Problem[];
}

/** An edit. Items are named by their stable IDs. */
export type Command =
  | { type: "rename"; item: string; name: string }
  | { type: "move_items"; items: string[]; bank: string; index: number | null }
  | { type: "place_sounds"; items: string[]; bank: string; slot: number; copy: boolean }
  | { type: "swap_sounds"; a: string; b: string }
  | { type: "number_bank"; bank: string; numbering: Numbering | null }
  | { type: "new_bank"; category: Category; name: string }
  | { type: "rename_bank"; bank: string; name: string }
  | { type: "delete_bank"; bank: string }
  /** With `dependents`, what only the deleted items used goes too (sounds of files, samples of sounds). */
  | { type: "delete"; items: string[]; dependents: boolean }
  | { type: "cleanup"; unlinked: boolean; unassigned: boolean }
  | { type: "repair"; check_values: boolean; sample_addresses: boolean }
  /** Copies of this set's own files (set 0), or items of another open set: pass its handle to `applyCommand`. */
  | { type: "import"; set: number; items: string[]; bank: string; index: number | null; slot: number | null };

export interface Change { kind: string; text: string }
export interface Applied { label: string; changes?: Change[]; summary: Summary }

export interface Plan {
  changes: Change[];
  warnings: string[];
  errors: string[];
  memory_before: Meter[];
  memory_after: Meter[];
  files_total: number;
  files_copied: number;
  files_renamed: number;
  files_imported: number;
  files_rewritten: string[];
  load_note: string;
}

export interface SaveReport {
  dest: string;
  files_copied: number;
  files_rewritten: number;
  bytes: number;
  write_ms: number;
  verify_ms: number;
}

export const inDesktopApp = isTauri();
const BRIDGE = "http://127.0.0.1:1430";

async function bridge<T>(path: string, body: unknown): Promise<T> {
  let response: Response;
  try {
    // no content-type header: keeps this a "simple" request the bridge can answer directly
    response = await fetch(BRIDGE + path, { method: "POST", body: JSON.stringify(body) });
  } catch {
    throw new Error("The preview bridge is not running (start it with: pa5x serve)");
  }
  const data = await response.json();
  if (!response.ok) throw new Error(data.error ?? "request failed");
  return data as T;
}

/** Errors from the engine arrive as plain strings; give every caller a readable message. */
export const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));

export function openSet(path: string): Promise<Opened> {
  return inDesktopApp ? invoke<Opened>("open_set", { path }) : bridge<Opened>("/open", { path });
}

/** Start a new, empty set. It only becomes a set on disk with Save As New Set. */
export function newSet(name: string): Promise<Opened> {
  return inDesktopApp ? invoke<Opened>("new_set", { name }) : bridge<Opened>("/new", { name });
}

/** What is missing from work that only partly came back. */
export interface PartialWork {
  /** Steps in the work file, and how many of them (from the first on) were done again. */
  steps: number;
  done: number;
  /** Why step `done + 1` could not be done again. */
  reason: string;
  /** The steps left out, in words; the first is the one that failed. */
  left_out: string[];
}
/** Saved work, opened again: its set, with every step done again. */
export interface OpenedWork extends Opened {
  /** The work is on a new set. */
  new: boolean;
  /** Sets items were copied from. */
  donors: string[];
  /** Steps that could not be done again, and why. */
  notes: string[];
  /** Set when steps were left out: this work must not be saved over the file it came from. */
  partial: PartialWork | null;
}
export function openWork(path: string): Promise<OpenedWork> {
  return inDesktopApp ? invoke<OpenedWork>("open_work", { path }) : bridge<OpenedWork>("/open_work", { path });
}

export function closeSet(handle: number): Promise<void> {
  return inDesktopApp ? invoke<void>("close_set", { handle }) : bridge<void>("/close", { handle });
}

function call<T>(handle: number, name: string, args: Record<string, unknown> = {}): Promise<T> {
  return inDesktopApp
    ? invoke<T>("call_set", { handle, name, args })
    : bridge<T>("/query", { handle, name, args });
}

export const listItems = (handle: number, category: Category) => call<Row[]>(handle, "list", { category, bank: null });
export const itemDetails = (handle: number, id: string) => call<Details>(handle, "details", { id });
export const listProblems = (handle: number) => call<Problem[]>(handle, "problems");
/** Do an edit. `from` is the handle of the set an import takes its items from. */
export const applyCommand = (handle: number, command: Command, from?: number) =>
  call<Applied>(handle, "apply", from === undefined ? { command } : { command, from });
export interface Found { id: string; name: string; kind: string; category: Category; bank: string }
/** Items by name, across every type. */
export const searchItems = (handle: number, query: string) => call<Found[]>(handle, "search", { query });
/** What a command would change, without doing it. */
export const previewCommand = (handle: number, command: Command) => call<{ label: string; changes: Change[] }>(handle, "preview", { command });
export const undo = (handle: number) => call<Applied>(handle, "undo");
export const redo = (handle: number) => call<Applied>(handle, "redo");
export const getPlan = (handle: number) => call<Plan>(handle, "plan");
/** Save the work in progress (the steps done so far) to a work file. `keep`: a file it must not be saved over. */
export const saveWork = (handle: number, path: string, isNew: boolean, keep?: string) =>
  call<{ path: string; steps: number }>(handle, "save_work", { path, new: isNew, ...(keep ? { keep } : {}) });
export const saveAs = (handle: number, dest: string) => call<SaveReport>(handle, "save_as", { dest });

/** Ask for a folder. Returns null when cancelled. */
export async function pickFolder(title: string, fallback: string): Promise<string | null> {
  if (inDesktopApp) {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const picked = await open({ directory: true, multiple: false, title });
    return typeof picked === "string" ? picked : null;
  }
  return window.prompt(title, fallback);
}

const WORK_FILTER = [{ name: "PA5X Set Manager work", extensions: ["pa5xwork"] }];
export const isWorkFile = (path: string) => /\.pa5xwork$/i.test(path);

/** Ask for a work file: to open, or (with `suggested`) where to save one. Returns null when cancelled. */
export async function pickWorkFile(suggested?: string): Promise<string | null> {
  if (inDesktopApp) {
    const dialog = await import("@tauri-apps/plugin-dialog");
    if (suggested === undefined) {
      const picked = await dialog.open({ multiple: false, title: "Open work", filters: WORK_FILTER });
      return typeof picked === "string" ? picked : null;
    }
    return dialog.save({ title: "Save work", defaultPath: suggested, filters: WORK_FILTER });
  }
  const typed = window.prompt(suggested === undefined ? "Work file to open" : "Save work as", suggested ?? "");
  return typed ? (isWorkFile(typed) ? typed : `${typed}.pa5xwork`) : null;
}

export const pickSetFolder = (title = "Open a .KST set folder") => pickFolder(title, "D:/MySet.KST");

/** Folders dropped onto the window from Explorer: called with the path and the drop's x position. */
export async function onFolderDrop(handler: (path: string, x: number) => void): Promise<() => void> {
  if (!inDesktopApp) return () => {};
  const { getCurrentWebview } = await import("@tauri-apps/api/webview");
  return getCurrentWebview().onDragDropEvent((event) => {
    if (event.payload.type === "drop" && event.payload.paths.length > 0) {
      handler(event.payload.paths[0], event.payload.position.x / window.devicePixelRatio);
    }
  });
}

/** Show a file or folder in Explorer (desktop app only). */
export async function revealInExplorer(path: string): Promise<void> {
  if (!inDesktopApp) return;
  const { revealItemInDir } = await import("@tauri-apps/plugin-opener");
  await revealItemInDir(path);
}

/** The window's title bar. */
export async function setWindowTitle(title: string): Promise<void> {
  document.title = title;
  if (!inDesktopApp) return;
  const { getCurrentWindow } = await import("@tauri-apps/api/window");
  await getCurrentWindow().setTitle(title);
}

/**
 * Ask whether work that is not saved may be discarded. In the desktop app `window.confirm` answers
 * with a promise, which counts as "yes" when it is not awaited; so ask through here, and await it.
 */
export async function confirmDiscard(message: string): Promise<boolean> {
  if (!inDesktopApp) return window.confirm(message);
  const { confirm } = await import("@tauri-apps/plugin-dialog");
  return confirm(message, { title: "PA5X Set Manager", kind: "warning", okLabel: "Discard", cancelLabel: "Keep working" });
}

/**
 * Ask before the window closes while `atRisk` says there is unsaved work. After the answer it is
 * asked again with what the user agreed to lose, so work done meanwhile is not lost unseen. When
 * the question cannot be shown, `closeUnasked` decides; `asked` hears of each one that was.
 * Returns a function that stops asking.
 */
export async function confirmBeforeClose<T>(atRisk: (agreed: T | null) => { question: string; work: T } | null, asked: () => void, closeUnasked: (work: T) => boolean): Promise<() => void> {
  if (!inDesktopApp) {
    const handler = (e: BeforeUnloadEvent) => {
      if (atRisk(null)) e.preventDefault();
    };
    window.addEventListener("beforeunload", handler);
    return () => window.removeEventListener("beforeunload", handler);
  }
  const { getCurrentWindow } = await import("@tauri-apps/api/window");
  return getCurrentWindow().onCloseRequested(async (event) => {
    for (let risk = atRisk(null); risk; risk = atRisk(risk.work)) {
      try {
        const { confirm } = await import("@tauri-apps/plugin-dialog");
        const close = await confirm(risk.question, { title: "PA5X Set Manager", kind: "warning", okLabel: "Close", cancelLabel: "Keep working" });
        asked();
        if (!close) return event.preventDefault();
      } catch {
        if (!closeUnasked(risk.work)) return event.preventDefault();
      }
    }
  });
}

export function formatBytes(n: number): string {
  if (n >= 1024 ** 3) return `${(n / 1024 ** 3).toFixed(2)} GB`;
  if (n >= 1024 ** 2) return `${(n / 1024 ** 2).toFixed(n >= 100 * 1024 ** 2 ? 1 : 2)} MB`;
  if (n >= 1024) return `${(n / 1024).toFixed(n >= 100 * 1024 ? 0 : 1)} KB`;
  return `${n} B`;
}

export const formatCount = (n: number) => n.toLocaleString("en-US");

/** Categories whose items sit in banks the organiser can change. */
export const FILE_CATEGORIES: Category[] = ["styles", "keyboard_sets", "pads"];
export const SOUND_CATEGORIES: Category[] = ["sounds", "drum_kits"];
export const isFileCategory = (c: Category) => FILE_CATEGORIES.includes(c);
export const isSoundCategory = (c: Category) => SOUND_CATEGORIES.includes(c);
/** Categories the keyboard-style Tile View makes sense for. */
export const hasTileView = (c: Category) => isFileCategory(c) || isSoundCategory(c);
