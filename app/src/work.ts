// The rules that keep work from being lost, apart from the window so they can be tested alone:
//   node --test app/tests/work.test.ts
// Replies from the engine can arrive late and out of order; each rule says what one may change.

/** What the rules need to know of an open set. */
export interface Work {
  handle: number;
  /** Goes up with every edit, undo and redo. */
  version: number;
  revealToken: number;
  summary: { history: { dirty: boolean } };
  /** The work file this work is saved in, if it has one; changes are then saved as they are made. */
  workPath?: string;
  /** The work file this work only partly came back from. It still has every step, so nothing is saved over it. */
  recoveredFrom?: string;
  /** `version` at the last save of the work. */
  savedVersion?: number;
  /** Which choice of a file `workPath` comes from: a later choice has a higher number. */
  choice?: number;
}

/**
 * Work that would be lost: the one answer behind the title mark, the questions before closing or
 * replacing, Save and the status bar. Work with a file (or recovered from one) is compared with its
 * last save, because undoing every edit is a change to that file too; other work counts once it
 * differs from the set on disk.
 */
export const unsaved = (now: Work | null) =>
  !!now && (now.workPath || now.recoveredFrom ? now.savedVersion !== now.version : now.summary.history.dirty);

/** Whether this is still the same work: the same set, and nothing done to it since. */
const sameWork = (now: Work | null, then: Work | null) => !!now && now.handle === then?.handle && now.version === then.version;

/**
 * Whether the work may go: nothing in it is unsaved, or it is still exactly what may be lost, because
 * the user agreed to that or because it is what was exported.
 */
export const mayDiscard = (now: Work | null, agreed: Work | null) => !unsaved(now) || sameWork(now, agreed);

/**
 * Closing the window when the question about unsaved work cannot be shown: not the first time, but
 * at a second try with the same work, so nobody is trapped.
 */
export function closingUnasked() {
  let warned: Work | null = null;
  return {
    /** A question could be shown after all: the next one that cannot is a first time again. */
    asked() {
      warned = null;
    },
    /** The question could not be shown. Whether to close all the same; `pending`: an edit is on its way. */
    mayClose(now: Work, pending: boolean) {
      const again = !pending && sameWork(now, warned);
      warned = now;
      return again;
    },
  };
}

/**
 * Why something prepared for the set `handle` may not be done now, or null when it may. `loading`:
 * what is being opened in place of the set that is open; from then on that set must stay as it is.
 */
export const refusal = (now: Work | null, handle: number, loading: string | null) =>
  loading ? `Wait until ${loading} is open.` : now?.handle !== handle ? "That was meant for a set that is no longer open." : null;

/** An edit of the set `handle` is done. A reply for a set that is no longer open here changes nothing. */
export const edited = <T extends Work>(now: T | null, handle: number, change: Partial<T>): T | null =>
  now?.handle === handle ? { ...now, ...change, version: now.version + 1, revealToken: now.revealToken + 1 } : now;

/** A save that worked: what was asked for, when it was asked. */
export interface Save {
  handle: number;
  version: number;
  path: string;
  /** Set when the user chose the file for this save: the number of that choice. */
  choice?: number;
}

/**
 * Whether a save may still write to its file when its turn comes. A file chosen for it is always
 * written; otherwise it must still be the file of the same set, not one the work has moved on from.
 */
export const mayWrite = (now: Work | null, save: Save) =>
  save.choice !== undefined || (now?.handle === save.handle && now.workPath === save.path);

/**
 * A save worked. The file chosen last stays the work's file, whichever save is done first; a save
 * to any other file, or of a set that is no longer open here, changes nothing.
 */
export function saved<T extends Work>(now: T | null, save: Save): T | null {
  if (now?.handle !== save.handle) return now;
  if (save.choice === undefined ? now.workPath !== save.path : save.choice < (now.choice ?? 0)) return now;
  // a file never goes back to an older version: the engine writes what it has when its turn comes
  const version = now.workPath === save.path ? Math.max(save.version, now.savedVersion ?? 0) : save.version;
  return { ...now, workPath: save.path, savedVersion: version, choice: save.choice ?? now.choice };
}

/** Runs jobs one after another, in the order they were given, so replies come in that order too. */
export function oneAtATime() {
  let last: Promise<unknown> = Promise.resolve();
  let waiting = 0;
  return {
    run<T>(job: () => Promise<T>): Promise<T> {
      waiting++;
      const done = last.then(job).finally(() => waiting--);
      last = done.catch(() => {});
      return done;
    },
    /** Whether a job is running or waiting. */
    busy: () => waiting > 0,
    /** Resolves when nothing is left, including the next step of an action that takes several. */
    async idle() {
      while (waiting > 0) {
        await last;
        await new Promise((next) => setTimeout(next));
      }
    },
  };
}
