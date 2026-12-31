// Run from the root folder: node --test app/tests/work.test.ts   (Node 22.18 or later)
import assert from "node:assert/strict";
import { test } from "node:test";
import { closingUnasked, edited, mayDiscard, mayWrite, oneAtATime, refusal, saved, unsaved } from "../src/work.ts";
import type { Work } from "../src/work.ts";

const work = (more: Partial<Work> = {}, dirty = false): Work => ({ handle: 1, version: 0, revealToken: 0, summary: { history: { dirty } }, ...more });
const later = <T>(ms: number, value: T) => new Promise<T>((done) => setTimeout(done, ms, value));

test("#6: undoing the last edit of saved work is unsaved until the file has it", () => {
  let now: Work | null = work({ version: 1 }, true);
  now = saved(now, { handle: 1, version: 1, path: "a", choice: 1 });
  assert.equal(unsaved(now), false);
  now = edited(now, 1, { summary: { history: { dirty: false } } }); // undone: the set looks untouched
  assert.equal(unsaved(now), true, "while the save is pending, and after it failed");
  assert.equal(unsaved(saved(now, { handle: 1, version: 2, path: "a" })), false, "a retry that works settles it");
});

test("work without a file counts only when it differs from the set", () => {
  assert.equal(unsaved(null), false);
  assert.equal(unsaved(work()), false, "untouched");
  assert.equal(unsaved(work({ version: 1 }, true)), true, "edited");
  assert.equal(unsaved(work({ version: 2 })), false, "edited and undone");
});

test("#5: recovered work is unsaved until it has a file of its own", () => {
  const now = work({ recoveredFrom: "original" });
  assert.equal(unsaved(now), true);
  assert.equal(unsaved(saved(now, { handle: 1, version: 0, path: "copy", choice: 1 })), false);
});

test("A1: a late reply for another set changes nothing", () => {
  const recovered = work({ handle: 2, recoveredFrom: "original" });
  assert.equal(saved(recovered, { handle: 1, version: 0, path: "original", choice: 1 }), recovered);
  assert.equal(edited(recovered, 1, {}), recovered);
  assert.equal(saved(null, { handle: 1, version: 0, path: "a", choice: 1 }), null);
});

test("A7: the file chosen last stays, whichever save is done first", () => {
  const [first, second] = [{ handle: 1, version: 1, path: "first", choice: 1 }, { handle: 1, version: 1, path: "second", choice: 2 }];
  const now = work({ version: 1 }, true);
  assert.equal(saved(saved(now, first), second)?.workPath, "second");
  assert.equal(saved(saved(now, second), first)?.workPath, "second");
  // a plain save to the file from before does not count as choosing it again
  const moved = saved(work({ version: 1, workPath: "old", savedVersion: 1 }), { ...second, path: "new" });
  assert.equal(saved(moved, { handle: 1, version: 1, path: "old" }), moved);
});

test("a save says only what it saved", () => {
  const now = work({ version: 3, workPath: "a", savedVersion: 2 });
  assert.equal(unsaved(saved(now, { handle: 1, version: 2, path: "a" })), true, "an edit made meanwhile is still unsaved");
  assert.equal(saved({ ...now, savedVersion: 3 }, { handle: 1, version: 1, path: "a" })?.savedVersion, 3, "an older reply takes nothing back");
});

test("A4, A6: only what the user agreed to lose may go", () => {
  const asked = work({ version: 1 }, true);
  assert.equal(mayDiscard(asked, null), false);
  assert.equal(mayDiscard(asked, asked), true);
  assert.equal(mayDiscard(edited(asked, 1, {}), asked), false, "edited after the question");
  assert.equal(mayDiscard({ ...asked, handle: 2 }, asked), false, "another set");
  assert.equal(mayDiscard(work({ version: 5 }), null), true, "nothing to lose, nothing to ask");
});

test("A10: an exported set may go without a question only as it was exported", () => {
  const exported = work({ version: 1 }, true);
  assert.equal(mayDiscard(exported, exported), true);
  const now = edited(edited(exported, 1, {}), 1, {});
  assert.equal(mayDiscard(now, exported), false, "edited after the export");
  assert.equal(mayDiscard({ ...exported, handle: 2 }, exported), false, "another set");
});

test("A9, A11: an action runs only on the set it was prepared for, and not while that is being replaced", () => {
  assert.equal(refusal(work(), 1, null), null);
  assert.match(refusal(work({ handle: 2 }), 1, null)!, /no longer open/);
  assert.match(refusal(null, 1, null)!, /no longer open/);
  assert.match(refusal(work(), 1, "Other.KST")!, /Wait until Other\.KST is open/);
});

test("A12: without the question the window closes only at a second try with the same work", () => {
  const now = work({ version: 1 }, true);
  const closing = closingUnasked();
  assert.equal(closing.mayClose(now, false), false, "the first try");
  assert.equal(closing.mayClose(now, true), false, "an edit is on its way");
  assert.equal(closing.mayClose(now, false), true, "the second");
  assert.equal(closing.mayClose(edited(now, 1, {})!, false), false, "newer work starts over");
});

test("A15: a question that was shown takes back the permission to close without one", () => {
  const now = work({ version: 1 }, true);
  const closing = closingUnasked();
  assert.equal(closing.mayClose(now, false), false, "it failed");
  closing.asked(); // it worked, and the user kept working
  assert.equal(closing.mayClose(now, false), false, "it failed again: a first time again");
  assert.equal(closing.mayClose(now, false), true);
});

test("A14: a queued save leaves a file alone that the work has moved on from", () => {
  const now = work({ version: 2, workPath: "A", savedVersion: 1 });
  const save = { handle: 1, version: 2, path: "A" };
  assert.equal(mayWrite(now, save), true);
  const moved = saved(now, { handle: 1, version: 1, path: "B", choice: 1 });
  assert.equal(mayWrite(moved, save), false, "B was chosen before its turn came");
  assert.equal(unsaved(moved), true, "so the newest version is still to be saved, to B");
  assert.equal(mayWrite(moved, { ...save, path: "B" }), true);
  assert.equal(mayWrite(work({ handle: 2, workPath: "A" }), save), false, "another set");
  assert.equal(mayWrite(moved, { ...save, choice: 2 }), true, "a file the user chose is always written");
});

test("A6: edits are done one at a time, in order, also after one fails", async () => {
  const edits = oneAtATime();
  const log: string[] = [];
  const job = (name: string, ms: number) => edits.run(async () => {
    log.push(`${name} starts`);
    await later(ms, null);
    log.push(`${name} ends`);
    if (name === "undo") throw new Error("refused");
  });
  const [undo, redo] = [job("undo", 20), job("redo", 1)];
  assert.equal(edits.busy(), true);
  await assert.rejects(undo, /refused/);
  await redo;
  assert.deepEqual(log, ["undo starts", "undo ends", "redo starts", "redo ends"]);
  assert.equal(edits.busy(), false);
});

test("A6: waiting for the edits includes the next step of the same action", async () => {
  const edits = oneAtATime();
  let steps = 0;
  // as in the window, where a step comes back through a few functions before the next one starts
  const step = async () => await edits.run(() => later(2, steps++));
  const labelled = async () => await step();
  const action = async () => {
    for (let i = 0; i < 3; i++) await labelled();
  };
  action();
  await edits.idle();
  assert.equal(steps, 3);
});
