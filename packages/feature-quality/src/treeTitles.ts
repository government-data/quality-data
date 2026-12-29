/**
 * The explorer's side panel scrolls up and down only, so a long name in the
 * tree ends in "…" (quality.css). Its full text is given as a tooltip when
 * the pointer or the keyboard reaches it, and only while it is cut; a part
 * with a tooltip of its own ("Abrir en el editor") shows the full text
 * above it.
 */

/** The parts of a tree row that may be cut: names, their notes and links. */
export const CUT_PARTS = ".qd-mono, .qd-hint, a.qd-link";

/** The tooltip of a part: its full text when cut, then its own tooltip. */
export function cutTitle(text: string, own: string, cut: boolean): string {
  if (!cut || !text) return own;
  return own ? `${text}\n${own}` : text;
}

/** Sets the tooltip of the part of a row under `target`. */
export function titleIfCut(target: EventTarget | null): void {
  if (!(target instanceof Element)) return;
  const part = target.closest(CUT_PARTS);
  if (!(part instanceof HTMLElement) || part.closest(".qd-tree") === null) return;
  if (part.dataset.qdOwnTitle === undefined) part.dataset.qdOwnTitle = part.title;
  const text = (part.textContent ?? "").replace(/\s+/g, " ").trim();
  const title = cutTitle(text, part.dataset.qdOwnTitle, part.scrollWidth > part.clientWidth);
  if (title) part.title = title;
  else part.removeAttribute("title");
}
