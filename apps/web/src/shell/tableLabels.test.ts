// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { columnNames, labelCells, rowLabels, watchTables } from "./tableLabels";

function table(html: string): HTMLTableElement {
  const t = document.createElement("table");
  t.innerHTML = html;
  return t;
}

describe("table labels", () => {
  it("gives spanning cells and unnamed columns no label", () => {
    expect(rowLabels(["A", "B", ""], [1, 1, 1])).toEqual(["A", "B", ""]);
    expect(rowLabels(["A", "B", "C"], [2, 1])).toEqual(["", "C"]);
    expect(rowLabels(["A"], [1, 1])).toEqual(["A", ""]);
  });

  it("names each cell after its column", () => {
    const t = table(
      "<thead><tr><th>Nombre</th><th> Estado </th><th></th></tr></thead>" +
        "<tbody><tr><td>a</td><td>b</td><td><button>x</button></td></tr></tbody>",
    );
    labelCells(t);
    const cells = Array.from(t.tBodies[0].rows[0].cells);
    expect(cells.map((c) => c.getAttribute("data-label"))).toEqual(["Nombre", "Estado", null]);
  });

  it("follows spanning headers and leaves spanning cells unnamed", () => {
    const t = table(
      '<thead><tr><th colspan="2">Rango</th><th>Fin</th></tr></thead>' +
        '<tbody><tr><td>1</td><td>2</td><td>3</td></tr><tr><td colspan="3">Sin datos</td></tr></tbody>',
    );
    expect(columnNames(t)).toEqual(["Rango", "Rango", "Fin"]);
    labelCells(t);
    expect(t.tBodies[0].rows[0].cells[2].getAttribute("data-label")).toBe("Fin");
    expect(t.tBodies[0].rows[1].cells[0].hasAttribute("data-label")).toBe(false);
  });

  it("does nothing on a table with no header", () => {
    const t = table("<tbody><tr><td>1</td></tr></tbody>");
    labelCells(t);
    expect(t.tBodies[0].rows[0].cells[0].hasAttribute("data-label")).toBe(false);
  });

  it("labels rows added later", async () => {
    const root = document.createElement("div");
    root.innerHTML = "<table><thead><tr><th>Máquina</th></tr></thead><tbody></tbody></table>";
    document.body.append(root);
    const stop = watchTables(root);
    const tr = document.createElement("tr");
    tr.innerHTML = "<td>lake-1</td>";
    root.querySelector("tbody")!.append(tr);
    await new Promise((r) => setTimeout(r, 50));
    expect(tr.cells[0].getAttribute("data-label")).toBe("Máquina");
    stop();
    root.remove();
  });
});
