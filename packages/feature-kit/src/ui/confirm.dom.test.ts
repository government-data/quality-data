// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { FOCUSABLE, trapTab } from "./confirm";

describe("the dialog's focusable controls", () => {
  it("are its enabled buttons and fields, in order, not the hidden ones", () => {
    const box = document.createElement("div");
    box.innerHTML = `
      <button id="close">x</button>
      <input id="typed" />
      <input type="hidden" />
      <button disabled>busy</button>
      <div tabindex="-1">box</div>
      <button id="cancel">Cancelar</button>
      <button id="confirm">Usar para capas</button>`;
    document.body.append(box);
    const inside = [...box.querySelectorAll<HTMLElement>(FOCUSABLE)];
    expect(inside.map((e) => e.id)).toEqual(["close", "typed", "cancel", "confirm"]);
    const last = inside[inside.length - 1];
    expect(trapTab(inside, last, false)?.id).toBe("close");
    box.remove();
  });
});
