/** Standard list selection: click = one, Ctrl+click = toggle, Shift+click = range from the anchor. */
export function pick(
  order: string[],
  selection: string[],
  anchor: string | null,
  id: string,
  keys: { ctrlKey: boolean; shiftKey: boolean; metaKey?: boolean },
): string[] {
  if (keys.shiftKey && anchor && order.includes(anchor)) {
    const [a, b] = [order.indexOf(anchor), order.indexOf(id)];
    const range = order.slice(Math.min(a, b), Math.max(a, b) + 1);
    return keys.ctrlKey ? [...new Set([...selection, ...range])] : range;
  }
  if (keys.ctrlKey || keys.metaKey) {
    return selection.includes(id) ? selection.filter((x) => x !== id) : [...selection, id];
  }
  return [id];
}
