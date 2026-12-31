import { useCallback, useEffect, useRef, useState } from "react";
import {
  Applied, BankInfo, Category, Command, Details, Found, Meter, Opened, PartialWork, Problem, applyCommand, closeSet, confirmBeforeClose, confirmDiscard, errorText,
  formatBytes, formatCount, getPlan, isFileCategory, isSoundCategory, isWorkFile, itemDetails, listItems, listProblems, newSet, openSet, openWork,
  pickSetFolder, pickWorkFile, redo, saveAs, saveWork, searchItems, setWindowTitle, undo,
} from "./api";
import { CleanupDialog, NumberingDialog, RenameDialog, SaveDialog } from "./Dialogs";
import { Dock, DockTab } from "./Dock";
import { ToolIcon, ToolName } from "./Icons";
import { Menu, MenuItem, MenuState } from "./Menu";
import { MAIN_TYPES, OTHER_TYPES, Pane, PaneState, currentBank } from "./Pane";
import { closingUnasked, edited, mayDiscard, mayWrite, oneAtATime, refusal, saved, unsaved } from "./work";
import { DragState, SOUND_SLOTS, TILE_LOOKS, TileLook } from "./TileView";
import "./App.css";

/** 0 = your set (the one being worked on), 1 = the set items are copied from (never changed). */
type Side = 0 | 1;
type Panes = [PaneState | null, PaneState | null];
const MINE: Side = 0;
const SOURCE: Side = 1;
const REMEMBER_KEY = "pa5x.openSets";
const DOCK_KEY = "pa5x.details";
const RECENT_KEY = "pa5x.recent";
const THEME_KEY = "pa5x.theme";
const TILE_KEY = "pa5x.tiles";
type Theme = "system" | "light" | "dark";
const folderOf = (path: string) => path.replace(/[\\/]+$/, "").replace(/[\\/][^\\/]*$/, "");
const nameOf = (path: string) => path.replace(/[\\/]+$/, "").split(/[\\/]/).pop() ?? path;

function readRecent(): string[] {
  try {
    const list = JSON.parse(localStorage.getItem(RECENT_KEY) ?? "[]");
    return Array.isArray(list) ? list.filter((x) => typeof x === "string") : [];
  } catch {
    return [];
  }
}

/** A memory figure as Windows shows one: label, "x of y", and a progress bar. */
function MemoryBar({ m }: { m: Meter }) {
  const show = (v: number) => (m.bytes ? formatBytes(v) : formatCount(v));
  const percent = m.max ? (m.used * 100) / m.max : 0;
  const level = percent > 100 ? "over" : percent >= 90 ? "near" : "ok";
  return (
    <div className="membar" title={m.max ? `${m.label}: ${show(m.used)} of ${show(m.max)} (${percent.toFixed(1)}%)` : `${m.label}: ${show(m.used)}`}>
      <div className="membar-text">
        <span>{m.label}</span>
        <span>{m.max ? `${show(m.used)} of ${show(m.max)}` : show(m.used)}</span>
      </div>
      <div className="progress" role="meter" aria-label={m.label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(percent)}>
        <span className={`progress-fill ${level}`} style={{ width: `${Math.min(100, percent)}%` }} />
      </div>
    </div>
  );
}

/** A toolbar button: icon and label, Windows style. */
function Tool({ icon, label, hint, onClick, disabled, wide }: { icon: ToolName; label?: string; hint: string; onClick: (e: React.MouseEvent<HTMLButtonElement>) => void; disabled?: boolean; wide?: boolean }) {
  return (
    <button className={wide ? "tool wide" : "tool"} onClick={onClick} disabled={disabled} title={hint} aria-label={label ? undefined : hint}>
      <ToolIcon name={icon} />
      {label && <span>{label}</span>}
    </button>
  );
}

/** `handle`: the set the dialog was opened for; what it does is only done to that one. */
type Dialog = { handle: number } & (
  | { kind: "rename"; id: string; name: string }
  | { kind: "numbering"; bank: BankInfo }
  | { kind: "bank"; category: Category; bank: BankInfo | null }
  | { kind: "cleanup" }
  | { kind: "recovered"; file: string; partial: PartialWork }
  | { kind: "export" }
);

const fresh = (opened: Opened, extra: Partial<PaneState> = {}): PaneState => ({
  ...opened, category: "styles", view: "tile", positions: {}, selection: [], selectedId: null, revealToken: 0, version: 0, ...extra,
});
const mineIs = (p: PaneState | null) => (p?.isNew ? "the new set" : p?.summary.name ?? "");

/** Says which steps of a work file did not come back, and that the file itself is safe. */
function RecoveredDialog({ file, partial, onSave, onClose }: { file: string; partial: PartialWork; onSave: () => void; onClose: () => void }) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
  const title = "Some steps could not be done again";
  const listed = partial.left_out.slice(0, 10);
  return (
    <div className="modal-backdrop">
      <div className="modal" role="alertdialog" aria-modal="true" aria-label={title}>
        <h2>{title}</h2>
        <p>{partial.done} of the {partial.steps} steps in {nameOf(file)} came back. Step {partial.done + 1} no longer works ({partial.reason}), so these were left out:</p>
        <div>
          {listed.map((what, i) => <div key={i}>{partial.done + 1 + i}. {what}</div>)}
          {partial.left_out.length > listed.length && <div>and {partial.left_out.length - listed.length} more</div>}
        </div>
        <p>{nameOf(file)} is not changed and still has every step. What came back is not saved yet: Save asks for a new file.</p>
        <div className="modal-buttons">
          <button className="button primary" onClick={onSave} autoFocus>Save Work As…</button>
          <button className="button" onClick={onClose}>Close</button>
        </div>
      </div>
    </div>
  );
}

export default function App() {
  const [panes, setPanes] = useState<Panes>([null, null]);
  /** The browser clicked last: the details panel and Find follow it. Edits always go to your set. */
  const [focus, setFocus] = useState<Side>(MINE);
  const [busy, setBusy] = useState<[boolean, boolean]>([false, false]);
  const [message, setMessage] = useState<{ text: string; error: boolean } | null>(null);
  const [details, setDetails] = useState<Details | null>(null);
  const [detailsError, setDetailsError] = useState<string | null>(null);
  const [problems, setProblems] = useState<Record<number, Problem[]>>({});
  const [tab, setTab] = useState<DockTab>("properties");
  const [dockHeight, setDockHeight] = useState(260);
  const [dockOpen, setDockOpen] = useState(() => localStorage.getItem(DOCK_KEY) === "open");
  const [trail, setTrail] = useState<{ side: Side; id: string }[]>([]);
  const [drag, setDrag] = useState<DragState | null>(null);
  const [dialog, setDialog] = useState<Dialog | null>(null);
  const [recent, setRecent] = useState<string[]>(readRecent);
  const [menu, setMenu] = useState<MenuState | null>(null);
  const [query, setQuery] = useState("");
  const [found, setFound] = useState<Found[] | null>(null);
  const [tileLook, setTileLook] = useState<TileLook>(() => (localStorage.getItem(TILE_KEY) as TileLook | null) ?? "plain");
  useEffect(() => localStorage.setItem(TILE_KEY, tileLook), [tileLook]);
  const [theme, setTheme] = useState<Theme>(() => (localStorage.getItem(THEME_KEY) as Theme | null) ?? "system");
  useEffect(() => {
    if (theme === "system") delete document.documentElement.dataset.theme;
    else document.documentElement.dataset.theme = theme;
    localStorage.setItem(THEME_KEY, theme);
  }, [theme]);
  /** Which menu of the menu bar is open, so moving across the bar switches menus as in Windows. */
  const [barMenu, setBarMenu] = useState<string | null>(null);
  const closedRef = useRef<{ name: string | null; at: number }>({ name: null, at: 0 });
  /** The panes as they are now; `panes` is what was drawn last. All changes go through `update`, so a
   *  check and the change it allows see the same state, however React groups its updates. */
  const panesRef = useRef(panes);
  const update = useCallback((change: (now: Panes) => Panes) => {
    panesRef.current = change(panesRef.current);
    setPanes(panesRef.current);
  }, []);
  /** Edits, undo and redo of your set, in the order they were asked for. */
  const [edits] = useState(oneAtATime);
  /** Saves of your work, and loading what takes its place: a work file is never read while it is written. */
  const [saves] = useState(oneAtATime);
  /** What is being opened in place of your set, if anything. Until it is there, your set stays as it is. */
  const loadingRef = useRef<string | null>(null);
  const choiceRef = useRef(0);
  /** Your work as it was when it was last exported. */
  const exportedRef = useRef<PaneState | null>(null);
  const [unasked] = useState(closingUnasked);
  const dragRef = useRef<DragState | null>(null);

  const patch = useCallback((side: Side, change: Partial<PaneState> | null) => {
    update((p) => {
      const next: Panes = [...p];
      next[side] = change === null ? null : p[side] ? { ...p[side]!, ...change } : null;
      return next;
    });
  }, [update]);
  /** Take in a reply about your set by one of the rules in work.ts. False: it was not for the work as it is now. */
  const settle = useCallback((rule: (now: PaneState | null) => PaneState | null) => {
    const now = panesRef.current[MINE];
    const next = rule(now);
    if (next !== now) update((p) => [next, p[SOURCE]]);
    return next !== now;
  }, [update]);
  const say = (text: string, error = false) => setMessage({ text, error });
  const working = (side: Side, on: boolean) => setBusy((b) => (side === MINE ? [on, b[1]] : [b[0], on]));
  const remember = (path: string) =>
    setRecent((list) => {
      const next = [path, ...list.filter((x) => x.toLowerCase() !== path.toLowerCase())].slice(0, 10);
      localStorage.setItem(RECENT_KEY, JSON.stringify(next));
      return next;
    });

  /**
   * For one action that discards your set. The function it gives does `go` if nothing unsaved is
   * lost by that, asking first where needed, and returns what `go` gives, or null if it was not done.
   * What the user agreed to lose is not asked about twice, but anything newer is; so call it again
   * when time has passed. `only`: the set the action is about, if it is about one.
   */
  const discarding = (question: (name: string) => string, agreed: PaneState | null, only?: number) => async <T,>(go: () => T): Promise<T | null> => {
    for (;;) {
      if (edits.busy() || saves.busy()) {
        await edits.idle();
        await saves.idle();
        continue;
      }
      const now = panesRef.current[MINE];
      if (only !== undefined && now?.handle !== only) return null;
      if (mayDiscard(now, agreed)) return go(); // nothing can come between the check and this
      if (!(await confirmDiscard(question(mineIs(now))))) return null;
      agreed = now;
    }
  };
  /** Replacing your set, one replacement at a time; `agreed`: work that may go without a question. */
  const replacing = (agreed: PaneState | null = null) => {
    if (!loadingRef.current) return discarding((name) => `Your work on ${name} is not saved. Discard it?`, agreed);
    say(`Wait until ${loadingRef.current} is open.`, true);
    return null;
  };
  /**
   * Load what takes the place of your set, and put it there. From the last check until it is there
   * or has failed, your set cannot change: `run`, `step` and `save` refuse, and an autosave waits.
   */
  const load = async <T extends Opened>(replace: ReturnType<typeof discarding>, what: string, open: () => Promise<T>, place: (opened: T) => void) => {
    const started = await replace(() => {
      loadingRef.current = what;
      return {
        done: saves.run(async () => {
          try {
            place(await open());
          } finally {
            loadingRef.current = null;
          }
        }),
      };
    });
    if (!started) return;
    working(MINE, true);
    setMessage(null);
    try {
      await started.done;
    } catch (e) {
      say(`Could not open ${what}: ${errorText(e)}`, true);
    } finally {
      working(MINE, false);
    }
  };

  /** Put a set in a browser, closing what was there. */
  const show = useCallback((side: Side, state: PaneState) => {
    const previous = panesRef.current[side];
    if (previous && previous.handle !== state.handle) closeSet(previous.handle).catch(() => {});
    update((p) => {
      const next: Panes = [...p];
      next[side] = state;
      return next;
    });
    setFocus(side);
    setDetails(null);
    setTrail((h) => h.filter((x) => x.side !== side));
  }, [update]);

  /** The set items are copied from. Opening one never touches your set. */
  const openSource = useCallback(async (path?: string | null) => {
    const folder = path ?? (await pickSetFolder("Copy from which set?"));
    if (!folder) return;
    working(SOURCE, true);
    try {
      show(SOURCE, fresh(await openSet(folder)));
      remember(folder);
      say(`Copying from ${nameOf(folder)}: select items and press Copy Selected, or drag them across.`);
    } catch (e) {
      say(`Could not open ${folder}: ${errorText(e)}`, true);
    } finally {
      working(SOURCE, false);
    }
  }, [show]);

  /** Open work saved earlier: its set, its steps, and the set it copied from. */
  const openSavedWork = useCallback(async (path?: string | null) => {
    const replace = replacing();
    if (!replace || !(await replace(() => true))) return;
    const file = path ?? (await pickWorkFile());
    if (!file) return;
    await load(replace, file, () => openWork(file), (work) => {
      // work that only partly came back has no file: saving it to this one would lose the other steps
      show(MINE, fresh(work, { isNew: work.new, ...(work.partial ? { recoveredFrom: file } : { workPath: file, savedVersion: 0 }) }));
      remember(file);
      const from = work.donors[work.donors.length - 1];
      if (from && panesRef.current[SOURCE]?.summary.root.toLowerCase() !== from.toLowerCase()) openSource(from);
      if (work.partial) setDialog({ kind: "recovered", handle: work.handle, file, partial: work.partial });
      if (work.notes.length) say(work.notes.join(" "), true);
      else say(`Opened ${nameOf(file)}: ${work.summary.history.steps} step${work.summary.history.steps === 1 ? "" : "s"} done again.`);
    });
  }, [show, openSource]);

  /** Open a set as your set; `agreed`: work that may go without a question. */
  const openMine = useCallback(async (path?: string | null, agreed: PaneState | null = null) => {
    if (path && isWorkFile(path)) return openSavedWork(path);
    const replace = replacing(agreed);
    if (!replace || !(await replace(() => true))) return;
    const folder = path ?? (await pickSetFolder());
    if (!folder) return;
    await load(replace, folder, () => openSet(folder), (opened) => {
      show(MINE, fresh(opened));
      remember(folder);
    });
  }, [show, openSavedWork]);

  /** Start a new, empty set as your set. The set that was open becomes the one to copy from. */
  const create = useCallback(async () => {
    const replace = replacing();
    if (!replace) return;
    await load(replace, "the new set", () => newSet("New Set"), (opened) => {
      const [mine, source] = panesRef.current;
      if (mine && !mine.isNew && !mine.summary.history.dirty && !source) {
        // keep the set that was open, as the one to copy from
        update(() => [fresh(opened, { isNew: true }), { ...mine, selection: [], selectedId: null }]);
        setFocus(MINE);
        setDetails(null);
        setTrail([]);
        say(`New set started. ${mine.summary.name} stays open beside it to copy from.`);
      } else {
        show(MINE, fresh(opened, { isNew: true }));
        say(source ? "New set started. Copy into it from the set beside it." : "New set started. Use Copy from set on the toolbar to fill it.");
      }
    });
  }, [show]);

  const close = useCallback(async (side: Side) => {
    const state = panesRef.current[side];
    if (!state) return;
    const go = () => {
      closeSet(state.handle).catch(() => {});
      patch(side, null);
      setFocus(MINE);
      setDetails(null);
      setTrail((h) => h.filter((x) => x.side !== side));
    };
    if (side === SOURCE) go();
    else await discarding((name) => `Close ${name} and discard the work that is not saved?`, null, state.handle)(go);
  }, [patch]);

  // reopen what was open last time, and remember what is open now
  const reopened = useRef(false);
  useEffect(() => {
    if (reopened.current) return; // in development React runs this twice
    reopened.current = true;
    try {
      const saved: (string | null)[] = JSON.parse(localStorage.getItem(REMEMBER_KEY) ?? "[]");
      if (saved[0]) openMine(saved[0]);
      if (saved[1]) openSource(saved[1]);
    } catch { /* nothing remembered */ }
  }, []); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    // work comes back through its work file, also when that only partly works; a new set that was never saved is not something to come back to
    const [mine, source] = panes;
    localStorage.setItem(REMEMBER_KEY, JSON.stringify([mine ? mine.workPath ?? mine.recoveredFrom ?? (mine.isNew ? null : mine.summary.root) : null, source?.summary.root ?? null]));
  }, [panes]);

  // ---------------------------------------------------------------- saving work

  /** Save the steps done so far to the work file; ask for one the first time (or with `as`). */
  const save = useCallback(async (as = false) => {
    const mine = panesRef.current[MINE];
    if (!mine) return;
    let path = mine.workPath;
    let choice: number | undefined;
    if (!path || as) {
      const from = mine.workPath ?? mine.recoveredFrom;
      const base = mine.recoveredFrom ? `${nameOf(mine.recoveredFrom).replace(/\.pa5xwork$/i, "")} (recovered)` : mine.isNew ? "New Set" : mine.summary.name.replace(/\.kst$/i, "");
      const folder = from ? folderOf(from) : folderOf(mine.isNew ? panesRef.current[SOURCE]?.summary.root ?? recent[0] ?? "D:\\x" : mine.summary.root);
      path = (await pickWorkFile(`${folder}\\${base}.pa5xwork`)) ?? undefined;
      if (!path) return;
      choice = ++choiceRef.current;
    }
    const why = refusal(panesRef.current[MINE], mine.handle, loadingRef.current);
    if (why) return say(why, true);
    const asked = { handle: mine.handle, version: mine.version, path, choice };
    try {
      const { file, current } = await saves.run(async () => {
        // when its turn comes the work may have another file, chosen meanwhile: then it goes there
        const now = panesRef.current[MINE];
        const file = mayWrite(now, asked) ? asked.path : now?.handle === asked.handle ? now.workPath : undefined;
        if (!file) throw new Error("that set is no longer open");
        await saveWork(asked.handle, file, !!mine.isNew, mine.recoveredFrom);
        return { file, current: settle((now) => saved(now, { ...asked, path: file })) };
      });
      remember(file);
      say(`Work saved to ${file}.${current ? " From now on every change is saved there as you make it." : ""}`);
    } catch (e) {
      say(`Could not save the work: ${errorText(e)}`, true);
    }
  }, [saves, settle, recent]);

  // once the work has a file, every change goes into it
  const mine = panes[MINE];
  const [autoHandle, autoPath, autoVersion, autoSaved, autoNew, autoKeep] = [mine?.handle, mine?.workPath, mine?.version, mine?.savedVersion, !!mine?.isNew, mine?.recoveredFrom];
  useEffect(() => {
    if (autoHandle === undefined || autoVersion === undefined || !autoPath || autoVersion === autoSaved) return;
    let cancelled = false;
    saves
      .run(async () => {
        // when its turn comes, there may be a newer version to save, another file or another set;
        // a newer version or another file has its own autosave
        const save = { handle: autoHandle, version: autoVersion, path: autoPath };
        if (cancelled || !mayWrite(panesRef.current[MINE], save)) return;
        await saveWork(autoHandle, autoPath, autoNew, autoKeep);
        if (!cancelled) settle((now) => saved(now, save));
      })
      .catch((e) => !cancelled && say(`Could not save the work to ${autoPath}: ${errorText(e)}`, true));
    return () => {
      cancelled = true;
    };
  }, [autoHandle, autoPath, autoVersion, autoSaved, autoNew, autoKeep, saves, settle]);

  // the title bar names your set and marks unsaved work; closing the window asks first
  const title = mine ? `${mine.isNew ? "New Set" : mine.summary.name}${unsaved(mine) ? " *" : ""} – PA5X Set Manager` : "PA5X Set Manager";
  useEffect(() => {
    setWindowTitle(title).catch(() => {});
  }, [title]);
  useEffect(() => {
    const stop = confirmBeforeClose<PaneState>((agreed) => {
      const work = panesRef.current[MINE];
      // an edit still on its way is not saved either
      if (!work || (mayDiscard(work, agreed) && (agreed || !edits.busy()))) return null;
      return { question: `Your work on ${mineIs(work)} is not saved (Save Work) and not exported. Close anyway?`, work };
    }, unasked.asked, (work) => {
      if (unasked.mayClose(work, edits.busy())) return true;
      say(`Your work on ${mineIs(work)} is not saved, and the question about that could not be shown. Save it, or close the window again to discard it.`, true);
      return false;
    });
    return () => {
      stop.then((f) => f()).catch(() => {});
    };
  }, [edits, unasked]);

  // search as you type, in the browser clicked last
  const shown = panes[focus] ?? panes[MINE];
  const shownSide: Side = panes[focus] ? focus : MINE;
  const searchHandle = shown?.handle;
  const searchVersion = shown?.version;
  useEffect(() => {
    if (searchHandle === undefined || query.trim().length < 2) {
      setFound(null);
      return;
    }
    let cancelled = false;
    const timer = window.setTimeout(() => {
      searchItems(searchHandle, query).then((list) => !cancelled && setFound(list)).catch(() => !cancelled && setFound([]));
    }, 180);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [query, searchHandle, searchVersion]);

  useEffect(() => localStorage.setItem(DOCK_KEY, dockOpen ? "open" : "closed"), [dockOpen]);
  const showDock = useCallback((t: DockTab) => {
    setTab(t);
    setDockOpen(true);
  }, []);

  // details of the selection in the browser clicked last, and that set's problems; both follow edits
  const selectedId = shown?.selectedId ?? null;
  useEffect(() => {
    setDetailsError(null);
    if (searchHandle === undefined || !selectedId) {
      setDetails(null);
      return;
    }
    let cancelled = false;
    itemDetails(searchHandle, selectedId)
      .then((d) => !cancelled && setDetails(d))
      .catch((e) => !cancelled && setDetailsError(errorText(e)));
    return () => {
      cancelled = true;
    };
  }, [searchHandle, selectedId, searchVersion]);
  useEffect(() => {
    if (searchHandle === undefined) return;
    let cancelled = false;
    listProblems(searchHandle).then((list) => !cancelled && setProblems((p) => ({ ...p, [searchHandle]: list }))).catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [searchHandle, searchVersion]);

  // ---------------------------------------------------------------- editing (always your set)

  /** Refuse what was prepared for a set that is no longer your set, or is about to be replaced. */
  const stillMine = useCallback((handle: number) => {
    const why = refusal(panesRef.current[MINE], handle, loadingRef.current);
    if (why) throw new Error(why);
  }, []);

  /**
   * Do one edit on the set `handle`, the one it was prepared for. Rejects with the reason when it is
   * refused. `from`: the set beside it that an import takes its items from.
   */
  const run = useCallback((handle: number, command: Command, select?: string[], from?: number): Promise<Applied> => {
    return edits.run(async () => {
      stillMine(handle);
      if (from !== undefined && panesRef.current[SOURCE]?.handle !== from) throw new Error("The set to copy from is no longer open.");
      const done = await applyCommand(handle, command, from);
      const change = { summary: done.summary, ...(select ? { selection: select, selectedId: select[0] ?? null } : {}) };
      if (settle((now) => edited(now, handle, change))) say(done.label);
      return done;
    });
  }, [edits, settle, stillMine]);

  const step = useCallback(async (which: "undo" | "redo") => {
    const state = panesRef.current[MINE];
    if (!state) return;
    try {
      await edits.run(async () => {
        stillMine(state.handle);
        const done = await (which === "undo" ? undo : redo)(state.handle);
        if (settle((now) => edited(now, state.handle, { summary: done.summary }))) say(`${which === "undo" ? "Undid" : "Redid"}: ${done.label}`);
      });
    } catch (e) {
      say(errorText(e), true);
    }
  }, [edits, settle, stillMine]);

  const startRename = useCallback((handle: number, id: string) => {
    const state = panesRef.current[MINE];
    if (state?.handle !== handle || !isFileCategory(state.category)) return;
    itemDetails(handle, id)
      .then((d) => panesRef.current[MINE]?.handle === handle && setDialog({ kind: "rename", handle, id, name: d.title }))
      .catch((e) => say(errorText(e), true));
  }, []);

  /** Delete the selection of your set; with `dependents`, what only it used goes too. */
  const remove = useCallback((dependents: boolean) => {
    const state = panesRef.current[MINE];
    if (!state || state.selection.length === 0 || !(isFileCategory(state.category) || isSoundCategory(state.category))) return;
    run(state.handle, { type: "delete", items: state.selection, dependents }, []).catch((e) => say(errorText(e), true));
  }, [run]);

  /**
   * Copy items of the other set into yours, with the sounds and samples they need.
   * `where`: a bank of your set and a place in it; or nothing, and then styles, keyboard sets and
   * pads go to the bank of the same name as the one they come from (made if it is missing), sounds
   * to the first free slots of `bankName`.
   */
  const copyIn = useCallback(async (category: Category, ids: string[], bankName: string | null, where?: { bank: string; at: number | null }) => {
    const [state, origin] = panesRef.current;
    if (!origin) return;
    if (!state) return say("Open your set, or start a New Set, to copy into.", true);
    if (ids.length === 0) return;
    const file = isFileCategory(category);
    if (!file && !isSoundCategory(category)) return say("Multisamples and samples come along with the sounds that use them; copy the sounds.", true);
    try {
      let bank = where?.bank ?? "";
      let shownBank = state.positions[category]?.bank ?? null;
      if (!where) {
        const banks = state.summary.categories.find((c) => c.key === category)?.banks;
        if (file) {
          const name = bankName || "Imported";
          const named = (list: BankInfo[] | undefined) => list?.find((b) => b.name.toLowerCase() === name.toLowerCase());
          let home = named(banks);
          if (!home) {
            const made = await run(state.handle, { type: "new_bank", category, name });
            home = named(made.summary.categories.find((c) => c.key === category)?.banks);
          }
          if (!home) return say(`Could not make the bank ${name}.`, true);
          bank = home.folder;
          shownBank = home.name;
        } else {
          bank = bankName ?? banks?.[0]?.name ?? "";
          shownBank = bank;
        }
      }
      await run(state.handle, { type: "import", set: 1, items: ids, bank, index: file ? where?.at ?? null : null, slot: file ? null : where?.at ?? null }, undefined, origin.handle);
      const now = panesRef.current[MINE];
      if (now?.handle === state.handle) patch(MINE, { category, ...(shownBank && !where ? { positions: { ...now.positions, [category]: { bank: shownBank, page: 0 } } } : {}) });
    } catch (e) {
      say(errorText(e), true);
    }
  }, [run, patch]);

  /** What a finished drag means, from the element it was dropped on. */
  const drop = useCallback(async (d: DragState, target: DOMStringMap, copy: boolean) => {
    const side = Number(target.side) as Side;
    const state = panesRef.current[MINE];
    if (target.drop === "page") return;
    if (side === SOURCE) {
      if (d.side === MINE) say("The set you copy from is never changed. Copy goes one way: into your set.", true);
      return;
    }
    if (!state) return;
    if (state.category !== d.category) return say("Drop it on the same type in your set.", true);
    try {
      if (d.side === SOURCE) {
        // from the other set: a copy, with everything the items need
        if (target.drop === "banks") return void (await copyIn(d.category, d.ids, d.bank));
        const file = isFileCategory(d.category);
        await copyIn(d.category, d.ids, d.bank, { bank: (file ? target.folder : target.bank) ?? "", at: target.drop === "cell" ? Number(target.pos) : null });
      } else if (target.drop === "banks") {
        return; // a bank is not reordered by dragging (yet)
      } else if (isFileCategory(d.category)) {
        const index = target.drop === "cell" ? Number(target.pos) : null;
        if (copy) await run(state.handle, { type: "import", set: 0, items: d.ids, bank: target.folder ?? "", index, slot: null });
        else await run(state.handle, { type: "move_items", items: d.ids, bank: target.folder ?? "", index }, d.ids);
      } else if (isSoundCategory(d.category)) {
        let slot = Number(target.pos);
        if (target.drop === "folder") {
          // into a bank: the first run of empty slots that holds them all
          const rows = await listItems(state.handle, d.category);
          const taken = new Set(rows.filter((r) => r.bank === target.bank && !d.ids.includes(r.id)).map((r) => r.pos));
          slot = -1;
          for (let s = 0; s + d.ids.length <= SOUND_SLOTS && slot < 0; s++) {
            if (d.ids.every((_, k) => !taken.has(s + k))) slot = s;
          }
          if (slot < 0) return say(`${target.bank} has no room for ${d.ids.length} sound(s) in a row.`, true);
        }
        await run(state.handle, { type: "place_sounds", items: d.ids, bank: target.bank ?? "", slot, copy }, copy ? undefined : d.ids);
      }
    } catch (e) {
      say(errorText(e), true);
    }
  }, [run, copyIn]);

  /** Mouse down on a tile: it becomes a drag once the pointer moves; otherwise it is a click. */
  const press = useCallback((side: Side, e: React.MouseEvent, id: string, ids: string[], label: string, bank: string | null) => {
    const state = panesRef.current[side];
    if (!state || !(isFileCategory(state.category) || isSoundCategory(state.category))) return;
    e.preventDefault(); // no text selection while dragging
    const start = { x: e.clientX, y: e.clientY };
    const plain = !e.ctrlKey && !e.shiftKey && !e.metaKey;
    dragRef.current = { side, category: state.category, ids, label, x: start.x, y: start.y, active: false, copy: e.ctrlKey || side === SOURCE, over: null, bank, whole: id === "" };
    let flip: { key: string; timer: number } | null = null;
    const clearFlip = () => {
      if (flip) window.clearTimeout(flip.timer);
      flip = null;
    };
    const targetAt = (x: number, y: number) => (document.elementFromPoint(x, y)?.closest("[data-drop]") as HTMLElement | null) ?? null;
    const onMove = (m: MouseEvent) => {
      const current = dragRef.current;
      if (!current) return;
      if (!current.active && Math.hypot(m.clientX - start.x, m.clientY - start.y) < 6) return;
      const el = targetAt(m.clientX, m.clientY);
      const over = el?.dataset.key ?? null;
      if (el?.dataset.drop === "page" && over) {
        // hovering over a page button flips to that page
        if (flip?.key !== over) {
          clearFlip();
          flip = { key: over, timer: window.setTimeout(() => el.click(), 450) };
        }
      } else {
        clearFlip();
      }
      const next = { ...current, active: true, x: m.clientX, y: m.clientY, copy: m.ctrlKey || side === SOURCE, over };
      dragRef.current = next;
      setDrag(next);
    };
    const onUp = (u: MouseEvent) => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      clearFlip();
      const current = dragRef.current;
      dragRef.current = null;
      setDrag(null);
      if (!current) return;
      if (!current.active) {
        // a plain click on one of several selected items selects just that one
        if (plain && ids.length > 1 && id) patch(side, { selection: [id], selectedId: id });
        return;
      }
      const el = targetAt(u.clientX, u.clientY);
      const why = refusal(panesRef.current[side], state.handle, null);
      if (el && why) say(why, true);
      else if (el) drop(current, el.dataset, u.ctrlKey);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  }, [drop, patch]);

  // ---------------------------------------------------------------- navigation

  /** Follow a link: show the item in its own type and select it. */
  const openItem = useCallback(async (side: Side, id: string, keep = true) => {
    const state = panesRef.current[side];
    if (!state) return;
    try {
      const d = await itemDetails(state.handle, id);
      if (panesRef.current[side]?.handle !== state.handle) return;
      if (keep && state.selectedId && state.selectedId !== id) {
        setTrail((h) => [...h.slice(-49), { side, id: state.selectedId! }]);
      }
      patch(side, { category: d.category, selection: [id], selectedId: id, revealToken: state.revealToken + 1 });
      setFocus(side);
      setTab((t) => (t === "problems" ? "properties" : t));
    } catch (e) {
      say(errorText(e), true);
    }
  }, [patch]);

  const back = useCallback(() => {
    const last = trail[trail.length - 1];
    if (!last) return;
    setTrail((h) => h.slice(0, -1));
    openItem(last.side, last.id, false);
  }, [trail, openItem]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const typing = (e.target as HTMLElement | null)?.closest("input, textarea, select");
      if (dialog || typing) return;
      const key = e.key.toLowerCase();
      const state = panesRef.current[MINE];
      const inMine = focus === MINE;
      if (e.ctrlKey && key === "o") e.shiftKey ? openSavedWork() : openMine();
      else if (e.ctrlKey && key === "n") create();
      else if (e.ctrlKey && key === "f") document.querySelector<HTMLInputElement>(".search input")?.focus();
      else if (e.ctrlKey && key === "z" && !e.shiftKey) step("undo");
      else if (e.ctrlKey && (key === "y" || (key === "z" && e.shiftKey))) step("redo");
      else if (e.ctrlKey && key === "s") save(e.shiftKey);
      else if (e.ctrlKey && key === "e") state && setDialog({ kind: "export", handle: state.handle });
      else if (e.altKey && e.key === "ArrowLeft") back();
      else if (e.ctrlKey && key === "a") { /* items are selected by the tiles or the list; never the whole window's text */ }
      else if (e.key === "F2") inMine && state?.selection.length === 1 && startRename(state.handle, state.selection[0]);
      else if (e.key === "Delete") inMine && remove(e.shiftKey);
      else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [focus, openMine, openSavedWork, create, back, step, save, startRename, remove, dialog]);

  const startResize = (e: React.MouseEvent) => {
    e.preventDefault();
    const [startY, startHeight] = [e.clientY, dockHeight];
    const onMove = (m: MouseEvent) => setDockHeight(Math.min(window.innerHeight - 360, Math.max(120, startHeight + startY - m.clientY)));
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  const source = panes[SOURCE];
  const history = mine?.summary.history;
  const t = shown?.timings;
  const status = message
    ? message.text
    : details
      ? `${details.title}  ·  ${details.kind}${details.bank ? ` in ${details.bank}` : ""}  ·  uses ${formatCount(details.uses.length)}, used by ${formatCount(details.used_by.length)}${details.problems.length ? `  ·  ${details.problems.length} problem${details.problems.length === 1 ? "" : "s"}` : ""}`
      : shown && t
        ? `${shown.summary.name}: ${formatCount(t.files)} files, opened in ${(t.total_ms / 1000).toFixed(1)} s · ${shown.summary.errors} errors, ${shown.summary.warnings} warnings`
        : "Ready";
  const isUnsaved = unsaved(mine);
  const canSave = isUnsaved || !!history?.dirty;
  const changes = !history?.steps ? "Changes undone" : `${history.steps} change${history.steps === 1 ? "" : "s"}`;
  const workState = !mine
    ? ""
    : isUnsaved
      ? mine.recoveredFrom && !mine.workPath
        ? `${history?.steps ? changes : "No changes"} · recovered, not saved`
        : `${changes} · not saved`
      : !history?.dirty
        ? "No changes"
        : `${changes} · saved in ${nameOf(mine.workPath ?? "")}`;
  const mineName = mine ? (mine.isNew ? "New Set" : mine.summary.name) : null;
  const mineBank = mine ? currentBank(mine) : null;
  const mineEditable = !!mine && isFileCategory(mine.category);
  const folders = recent.filter((r) => !isWorkFile(r));

  /** The "Copy from set" menu: the sets opened lately, then Browse. */
  const copyFromMenu = (el: HTMLElement) => {
    const r = el.getBoundingClientRect();
    const choices = folders.filter((f) => f.toLowerCase() !== mine?.summary.root.toLowerCase()).slice(0, 8);
    const items: MenuItem[] = [
      ...choices.map((path): MenuItem => ({ label: nameOf(path), shortcut: folderOf(path), checked: source?.summary.root.toLowerCase() === path.toLowerCase() ? true : undefined, onClick: () => openSource(path) })),
      ...(choices.length ? (["separator"] as MenuItem[]) : []),
      { label: "Browse…", onClick: () => openSource() },
      ...(source ? (["separator", { label: "Close the Copy from window", onClick: () => close(SOURCE) }] as MenuItem[]) : []),
    ];
    setMenu({ x: r.left, y: r.bottom + 2, items });
  };

  const barItems = (name: string): MenuItem[] => {
    const sel = mine?.selection ?? [];
    switch (name) {
      case "File":
        return [
          { label: "New set", shortcut: "Ctrl+N", onClick: create },
          { label: "Open set…", shortcut: "Ctrl+O", onClick: () => openMine() },
          { label: "Open work…", shortcut: "Ctrl+Shift+O", onClick: () => openSavedWork() },
          "separator",
          { label: "Save work", shortcut: "Ctrl+S", disabled: !canSave, onClick: () => save() },
          { label: "Save work as…", shortcut: "Ctrl+Shift+S", disabled: !mine, onClick: () => save(true) },
          { label: "Export as new set…", shortcut: "Ctrl+E", disabled: !mine, onClick: () => mine && setDialog({ kind: "export", handle: mine.handle }) },
          ...(recent.length ? (["separator"] as MenuItem[]) : []),
          ...recent.slice(0, 8).map((path, i): MenuItem => ({ label: `${i + 1}  ${nameOf(path)}`, shortcut: folderOf(path), onClick: () => openMine(path) })),
          "separator",
          { label: "Close set", disabled: !mine, onClick: () => close(MINE) },
        ];
      case "Edit":
        return [
          { label: history?.undo ? `Undo ${history.undo}` : "Undo", shortcut: "Ctrl+Z", disabled: !history?.undo, onClick: () => step("undo") },
          { label: history?.redo ? `Redo ${history.redo}` : "Redo", shortcut: "Ctrl+Y", disabled: !history?.redo, onClick: () => step("redo") },
          "separator",
          { label: "Rename…", shortcut: "F2", disabled: !mineEditable || sel.length !== 1, onClick: () => mine && startRename(mine.handle, sel[0]) },
          { label: "Delete", shortcut: "Del", disabled: sel.length === 0, onClick: () => remove(false) },
          { label: "Delete with what only it uses", shortcut: "Shift+Del", disabled: sel.length === 0, onClick: () => remove(true) },
          "separator",
          { label: "Find…", shortcut: "Ctrl+F", disabled: !shown, onClick: () => document.querySelector<HTMLInputElement>(".search input")?.focus() },
        ];
      case "View":
        return [
          ...MAIN_TYPES.map((t): MenuItem => ({ label: t.label, checked: mine?.category === t.key, disabled: !mine, onClick: () => patch(MINE, { category: t.key }) })),
          "separator",
          ...OTHER_TYPES.map((t): MenuItem => ({ label: t.label, checked: mine?.category === t.key, disabled: !mine, onClick: () => patch(MINE, { category: t.key, view: "list" }) })),
          "separator",
          { label: "Tiles", checked: mine?.view === "tile", disabled: !mine, onClick: () => patch(MINE, { view: "tile" }) },
          { label: "Details", checked: mine?.view === "list", disabled: !mine, onClick: () => patch(MINE, { view: "list" }) },
          "separator",
          ...TILE_LOOKS.map((l): MenuItem => ({ label: `Tile style: ${l.label}`, checked: tileLook === l.key, onClick: () => setTileLook(l.key) })),
          "separator",
          { label: "Details panel", checked: dockOpen, onClick: () => setDockOpen((o) => !o) },
          { label: "Light", checked: theme === "light", onClick: () => setTheme("light") },
          { label: "Dark", checked: theme === "dark", onClick: () => setTheme("dark") },
          { label: "Same as Windows", checked: theme === "system", onClick: () => setTheme("system") },
        ];
      case "Tools":
        return [
          { label: "Copy from another set…", onClick: () => openSource() },
          { label: "Clean up…", disabled: !mine, onClick: () => mine && setDialog({ kind: "cleanup", handle: mine.handle }) },
          "separator",
          { label: "New bank…", disabled: !mineEditable, onClick: () => mine && setDialog({ kind: "bank", handle: mine.handle, category: mine.category, bank: null }) },
          { label: "Rename bank…", disabled: !mineEditable || !mineBank?.folder, onClick: () => mine && mineBank && setDialog({ kind: "bank", handle: mine.handle, category: mine.category, bank: mineBank }) },
          { label: "Numbering…", disabled: !mineEditable || !mineBank?.folder, onClick: () => mine && mineBank && setDialog({ kind: "numbering", handle: mine.handle, bank: mineBank }) },
          { label: "Delete bank", disabled: !mineEditable || !mineBank?.folder || mineBank.count > 0, onClick: () => mine && mineBank && run(mine.handle, { type: "delete_bank", bank: mineBank.folder }).catch((e) => say(errorText(e), true)) },
        ];
      default:
        return [
          { label: "Keyboard shortcuts", onClick: () => say("Ctrl+N new set · Ctrl+O open · Ctrl+S save work · Ctrl+E export · Ctrl+Z / Ctrl+Y undo, redo · F2 rename · Del delete · Ctrl+F find · arrows move through the tiles") },
          { label: "About PA5X Set Manager", onClick: () => say("PA5X Set Manager 0.1 for the Korg Pa5X. Your sets are never changed; work is written as a new set with Export.") },
        ];
    }
  };
  const openBarMenu = (name: string, el: HTMLElement) => {
    const r = el.getBoundingClientRect();
    setBarMenu(name);
    setMenu({ x: r.left, y: r.bottom, items: barItems(name) });
  };

  return (
    <div className={drag?.active ? "app dragging" : "app"}>
      <div className="menubar" role="menubar" aria-label="Menu bar">
        {(["File", "Edit", "View", "Tools", "Help"] as const).map((name) => (
          <button
            key={name}
            role="menuitem"
            aria-haspopup="menu"
            aria-expanded={barMenu === name}
            className={barMenu === name ? "open" : undefined}
            onMouseDown={(e) => {
              e.preventDefault();
              const last = closedRef.current;
              if (last.name === name && performance.now() - last.at < 300) return; // a second click on an open menu closes it
              openBarMenu(name, e.currentTarget);
            }}
            onMouseEnter={(e) => barMenu && barMenu !== name && openBarMenu(name, e.currentTarget)}
          >
            {name}
          </button>
        ))}
      </div>

      <div className="toolbar" role="toolbar" aria-label="Toolbar">
        <Tool icon="new" label="New" hint="New set (Ctrl+N)" onClick={create} />
        <Tool icon="open" label="Open" hint="Open set (Ctrl+O)" onClick={() => openMine()} />
        <Tool icon="save" label="Save" hint={mine?.workPath ? (isUnsaved ? `Your last change is not in ${mine.workPath} yet. Save it (Ctrl+S)` : `Your work is saved in ${mine.workPath} as you go (Ctrl+S)`) : "Save your work so far, to carry on later (Ctrl+S). Nothing is exported yet."} onClick={() => save()} disabled={!canSave} />
        <span className="tool-sep" />
        <Tool icon="undo" hint={history?.undo ? `Undo: ${history.undo} (Ctrl+Z)` : "Nothing to undo"} onClick={() => step("undo")} disabled={!history?.undo} />
        <Tool icon="redo" hint={history?.redo ? `Redo: ${history.redo} (Ctrl+Y)` : "Nothing to redo"} onClick={() => step("redo")} disabled={!history?.redo} />
        <span className="tool-sep" />
        <button className={`tool${source ? " on" : ""}`} aria-haspopup="menu" title="Open another set in its own window and copy from it" onClick={(e) => copyFromMenu(e.currentTarget)}>
          <ToolIcon name="copyFrom" /><span>Copy from set</span><span className="caret">▾</span>
        </button>
        <Tool icon="clean" label="Clean up" hint="Remove unused samples and sounds, and repair the set; nothing is written until you export" onClick={() => mine && setDialog({ kind: "cleanup", handle: mine.handle })} disabled={!mine} />
        <Tool icon="export" label="Export set" hint="Review the plan and write your work as a new set folder for the keyboard (Ctrl+E). The set you started from is never changed." onClick={() => mine && setDialog({ kind: "export", handle: mine.handle })} disabled={!mine} />
        <span className="spacer" />
        <div className="search">
          <label className="searchbox">
            <ToolIcon name="search" />
            <input
              type="search"
              placeholder="Find in set (Ctrl+F)"
              aria-label="Find items of any type by name"
              value={query}
              disabled={!shown}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape") setQuery("");
                if (e.key === "Enter" && found?.[0]) {
                  openItem(shownSide, found[0].id);
                  setQuery("");
                }
              }}
            />
          </label>
          {found && (
            <div className="search-results" role="listbox" aria-label="Search results">
              {found.length === 0 && <div className="muted pad">Nothing with that name.</div>}
              {found.map((f) => (
                <button key={f.id} role="option" aria-selected={false} onClick={() => { openItem(shownSide, f.id); setQuery(""); }}>
                  <span className="found-kind">{f.kind}</span>
                  <span className="found-name">{f.name}</span>
                  <span className="found-bank">{f.bank}</span>
                </button>
              ))}
            </div>
          )}
        </div>
      </div>

      <main className={source || busy[SOURCE] ? "panes two" : "panes"}>
        <Pane
          side={MINE}
          title="Your set"
          state={mine}
          active={!!source && focus === MINE}
          busy={busy[MINE]}
          drag={drag}
          tileLook={tileLook}
          onActivate={() => setFocus(MINE)}
          onOpen={() => openMine()}
          onClose={() => close(MINE)}
          onChange={(change) => patch(MINE, change)}
          onSelect={(ids, primary) => {
            setFocus(MINE);
            patch(MINE, { selection: ids, selectedId: ids.includes(primary) ? primary : ids[ids.length - 1] ?? null });
            setTab((x) => (x === "problems" ? "properties" : x));
          }}
          onPress={(e, id, ids, label, bank) => press(MINE, e, id, ids, label, bank)}
          onNew={create}
          recent={recent}
          onOpenPath={(path) => openMine(path)}
          onRename={(id) => mine && startRename(mine.handle, id)}
          onNumbering={(bank) => mine && setDialog({ kind: "numbering", handle: mine.handle, bank })}
          onBankName={(category, bank) => mine && setDialog({ kind: "bank", handle: mine.handle, category, bank })}
          onDeleteBank={(bank) => mine && run(mine.handle, { type: "delete_bank", bank: bank.folder }).catch((e) => say(errorText(e), true))}
          onDetails={() => showDock("properties")}
          onDelete={remove}
        />
        {(source || busy[SOURCE]) && (
          <Pane
            side={SOURCE}
            title="The set to copy from"
            state={source}
            active={focus === SOURCE}
            busy={busy[SOURCE]}
            drag={drag}
            tileLook={tileLook}
            onActivate={() => setFocus(SOURCE)}
            onOpen={() => openSource()}
            onClose={() => close(SOURCE)}
            onChange={(change) => patch(SOURCE, change)}
            onSelect={(ids, primary) => {
              setFocus(SOURCE);
              patch(SOURCE, { selection: ids, selectedId: ids.includes(primary) ? primary : ids[ids.length - 1] ?? null });
              setTab((x) => (x === "problems" ? "properties" : x));
            }}
            onPress={(e, id, ids, label, bank) => press(SOURCE, e, id, ids, label, bank)}
            onNew={create}
            recent={[]}
            onOpenPath={(path) => openSource(path)}
            onRename={() => {}}
            onNumbering={() => {}}
            onBankName={() => {}}
            onDeleteBank={() => {}}
            onDetails={() => showDock("properties")}
            onDelete={() => {}}
            source={{ target: mineName, onCopy: (ids, bank) => source && copyIn(source.category, ids, bank) }}
          />
        )}
      </main>

      {dockOpen && <div className="splitter" role="separator" aria-orientation="horizontal" aria-label="Resize the details panel" onMouseDown={startResize} />}
      <div style={dockOpen ? { height: dockHeight } : undefined} className="dock-wrap">
        <Dock
          open={dockOpen}
          onToggle={() => setDockOpen((o) => !o)}
          tab={tab}
          onTab={showDock}
          details={details}
          detailsError={detailsError}
          problems={shown ? problems[shown.handle] ?? null : null}
          setName={shown ? (shown.isNew ? "New Set" : shown.summary.name) : null}
          onOpenItem={(id) => openItem(shownSide, id)}
        />
      </div>

      <div className="memory" aria-label="Keyboard memory this set needs">
        {(mine ?? shown)?.summary.memory.filter((m) => ["sample_bytes", "samples", "preload_bytes"].includes(m.key)).map((m) => <MemoryBar key={m.key} m={m} />)}
      </div>
      <footer className="statusbar">
        <span className={message?.error ? "status-text error-text" : "status-text"} title={status} role="status">{status}</span>
        <span className={`status-cell${isUnsaved ? " unsaved" : ""}`}>{workState || "No set open"}</span>
        <span className="status-cell">
          {(mine ?? shown)?.summary.memory.filter((m) => ["multisamples", "pcm_files"].includes(m.key)).map((m) => `${m.label} ${formatCount(m.used)}${m.max ? ` of ${formatCount(m.max)}` : ""}`).join("   ·   ")}
        </span>
      </footer>

      {drag?.active && (
        <div className="drag-ghost" style={{ left: drag.x + 14, top: drag.y + 12 }}>
          {drag.copy ? "Copy " : ""}{drag.label}
        </div>
      )}

      {menu && (
        <Menu
          menu={menu}
          onClose={() => {
            if (barMenu) closedRef.current = { name: barMenu, at: performance.now() };
            setBarMenu(null);
            setMenu(null);
          }}
        />
      )}

      {dialog?.kind === "rename" && mine && (
        <RenameDialog name={dialog.name} onClose={() => setDialog(null)} onRename={(name) => run(dialog.handle, { type: "rename", item: dialog.id, name })} />
      )}
      {dialog?.kind === "numbering" && mine && (
        <NumberingDialog
          bank={dialog.bank}
          current={mine.summary.numbering[dialog.bank.folder]}
          onClose={() => setDialog(null)}
          onApply={(numbering) => run(dialog.handle, { type: "number_bank", bank: dialog.bank.folder, numbering })}
        />
      )}
      {dialog?.kind === "bank" && mine && (
        <RenameDialog
          title={dialog.bank ? "Rename Bank" : "New Bank"}
          label="Bank name (the keyboard shows the folder name)"
          action={dialog.bank ? "Rename" : "Create"}
          name={dialog.bank?.name ?? ""}
          onClose={() => setDialog(null)}
          onRename={(name) => run(dialog.handle, dialog.bank ? { type: "rename_bank", bank: dialog.bank.folder, name } : { type: "new_bank", category: dialog.category, name })}
        />
      )}
      {dialog?.kind === "cleanup" && mine && (
        <CleanupDialog
          handle={dialog.handle}
          summary={mine.summary}
          onClose={() => setDialog(null)}
          onApply={async (commands) => {
            for (const command of commands) {
              // a step that changes nothing (already chosen, nothing to remove) is not an error here
              await run(dialog.handle, command, command.type === "delete" ? [] : undefined).catch((e) => {
                if (!errorText(e).includes("changes nothing")) throw e;
              });
            }
          }}
        />
      )}
      {dialog?.kind === "recovered" && mine && (
        <RecoveredDialog file={dialog.file} partial={dialog.partial} onClose={() => setDialog(null)} onSave={() => { setDialog(null); save(true); }} />
      )}
      {dialog?.kind === "export" && mine && (
        <SaveDialog
          version={mine.version}
          root={mine.summary.root}
          suggested={mine.isNew ? `${folderOf(mine.workPath ?? source?.summary.root ?? recent[0] ?? "D:\\Sets\\x")}\\${mine.workPath ? nameOf(mine.workPath).replace(/\.pa5xwork$/i, "") : "New Set"}.KST` : undefined}
          onPlan={() => edits.run(async () => {
            stillMine(dialog.handle);
            return getPlan(dialog.handle);
          })}
          onExport={(dest) => edits.run(async () => {
            stillMine(dialog.handle);
            const work = panesRef.current[MINE];
            const report = await saveAs(dialog.handle, dest);
            exportedRef.current = work;
            return report;
          })}
          onClose={() => setDialog(null)}
          onOpenSaved={(dest) => {
            setDialog(null);
            openMine(dest, exportedRef.current); // what was exported is safe; anything done since is asked about
          }}
        />
      )}
    </div>
  );
}
