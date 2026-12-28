/*
 * On a phone a table's rows show as cards (admin.css, under 600 px): the
 * header row is hidden and each cell shows its column's name above its
 * value. The name comes from the header cell above it, written on the cell
 * as `data-label`, so no page has to repeat its headers per cell.
 */

/** The column names of a table, one per column (a header spanning two
 * columns names both). */
export function columnNames(table: HTMLTableElement): string[] {
  const head = table.tHead?.rows[0];
  if (!head) return [];
  const names: string[] = [];
  for (const th of Array.from(head.cells)) {
    const name = (th.textContent ?? "").replace(/\s+/g, " ").trim();
    for (let i = 0; i < Math.max(1, th.colSpan); i++) names.push(name);
  }
  return names;
}

/** The label of each cell of a row, given the columns' names and the
 * cells' spans: a cell spanning several columns (an empty list's message)
 * or under a header with no text (a row's actions) gets "" (none). */
export function rowLabels(names: string[], spans: number[]): string[] {
  let column = 0;
  return spans.map((s) => {
    const span = Math.max(1, s);
    const name = span > 1 ? "" : (names[column] ?? "");
    column += span;
    return name;
  });
}

/** Writes each body cell's label as `data-label`; only changed cells are
 * touched. */
export function labelCells(table: HTMLTableElement): void {
  const names = columnNames(table);
  if (names.length === 0) return;
  for (const body of Array.from(table.tBodies)) {
    for (const row of Array.from(body.rows)) {
      const cells = Array.from(row.cells);
      const labels = rowLabels(
        names,
        cells.map((c) => c.colSpan),
      );
      cells.forEach((cell, i) => {
        const name = labels[i];
        if (name && cell.getAttribute("data-label") !== name) cell.setAttribute("data-label", name);
        if (!name && cell.hasAttribute("data-label")) cell.removeAttribute("data-label");
      });
    }
  }
}

/** Labels every table under `root` now and again whenever its content
 * changes (at most once per frame). Returns the function that stops it. */
export function watchTables(root: ParentNode & Node = document.body): () => void {
  let queued = false;
  const run = () => {
    queued = false;
    root.querySelectorAll("table").forEach(labelCells);
  };
  const observer = new MutationObserver(() => {
    if (queued) return;
    queued = true;
    requestAnimationFrame(run);
  });
  observer.observe(root, { childList: true, subtree: true, characterData: true });
  run();
  return () => observer.disconnect();
}
