// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { cutTitle, titleIfCut } from "./treeTitles";

function row(html: string, cut: boolean): HTMLElement {
  const ul = document.createElement("ul");
  ul.className = "qd-tree";
  ul.innerHTML = `<li>${html}</li>`;
  const part = ul.querySelector<HTMLElement>(".qd-mono, .qd-hint, a.qd-link")!;
  Object.defineProperty(part, "scrollWidth", { configurable: true, value: cut ? 300 : 100 });
  Object.defineProperty(part, "clientWidth", { configurable: true, value: 100 });
  return part;
}

describe("titles of cut names", () => {
  it("gives a cut name its full text", () => {
    const part = row('<span class="qd-mono">MAP-IDClientesJuridicas-required</span>', true);
    titleIfCut(part);
    expect(part.title).toBe("MAP-IDClientesJuridicas-required");
  });

  it("leaves a name that fits without one", () => {
    const part = row('<span class="qd-mono">nit</span>', false);
    titleIfCut(part);
    expect(part.hasAttribute("title")).toBe(false);
  });

  it("puts the full text above a part's own title", () => {
    const part = row('<a class="qd-link" title="Abrir">◆ Reglas globales</a>', true);
    titleIfCut(part);
    expect(part.title).toBe("◆ Reglas globales\nAbrir");
    Object.defineProperty(part, "scrollWidth", { configurable: true, value: 100 });
    titleIfCut(part);
    expect(part.title).toBe("Abrir");
  });

  it("joins the texts only when cut", () => {
    expect(cutTitle("P-26", "", false)).toBe("");
    expect(cutTitle("P-26", "Abrir", false)).toBe("Abrir");
    expect(cutTitle("MAP-x", "", true)).toBe("MAP-x");
    expect(cutTitle("", "Abrir", true)).toBe("Abrir");
  });

  it("takes the title back once the name fits again", () => {
    const part = row('<span class="qd-hint">también FecUltActualiza</span>', true);
    titleIfCut(part);
    Object.defineProperty(part, "scrollWidth", { configurable: true, value: 100 });
    titleIfCut(part);
    expect(part.hasAttribute("title")).toBe(false);
  });

  it("does nothing outside the tree", () => {
    const span = document.createElement("span");
    span.className = "qd-mono";
    titleIfCut(span);
    expect(span.hasAttribute("title")).toBe(false);
  });
});
