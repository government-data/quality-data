import { describe, expect, it } from "vitest";
import { confirmReady, failureText, initialFocus, trapTab } from "./confirm";

describe("confirmReady", () => {
  it("goes when nothing must be typed and nothing runs", () => {
    expect(confirmReady({})).toBe(true);
    expect(confirmReady({ typeToConfirm: "" })).toBe(true);
  });
  it("waits while the action runs", () => {
    expect(confirmReady({ pending: true })).toBe(false);
    expect(confirmReady({ pending: true, typeToConfirm: "b", typed: "b" })).toBe(false);
  });
  it("asks for the exact name, spaces around it forgiven", () => {
    expect(confirmReady({ typeToConfirm: "datos-a" })).toBe(false);
    expect(confirmReady({ typeToConfirm: "datos-a", typed: "datos" })).toBe(false);
    expect(confirmReady({ typeToConfirm: "datos-a", typed: "DATOS-A" })).toBe(false);
    expect(confirmReady({ typeToConfirm: "datos-a", typed: " datos-a " })).toBe(true);
  });
});

describe("initialFocus", () => {
  it("starts on cancel for what cannot be undone, on confirm otherwise", () => {
    expect(initialFocus({ tone: "danger" })).toBe("cancel");
    expect(initialFocus({ tone: "normal" })).toBe("confirm");
  });
  it("starts on the name's field when one must be typed", () => {
    expect(initialFocus({ tone: "danger", typeToConfirm: "x" })).toBe("typed");
  });
});

describe("trapTab", () => {
  const els = ["cancel", "field", "confirm"];
  it("wraps at both ends", () => {
    expect(trapTab(els, "confirm", false)).toBe("cancel");
    expect(trapTab(els, "cancel", true)).toBe("confirm");
  });
  it("leaves moves inside to the browser", () => {
    expect(trapTab(els, "cancel", false)).toBeUndefined();
    expect(trapTab(els, "confirm", true)).toBeUndefined();
  });
  it("brings an outside focus in", () => {
    expect(trapTab(els, null, false)).toBe("cancel");
    expect(trapTab(els, null, true)).toBe("confirm");
    expect(trapTab(els, "elsewhere", false)).toBe("cancel");
  });
  it("does nothing with no control", () => {
    expect(trapTab([], null, false)).toBeUndefined();
  });
});

describe("failureText", () => {
  it("says the error's message", () => {
    expect(failureText(new Error("bucket en uso"), "f")).toBe("bucket en uso");
    expect(failureText("sin conexión", "f")).toBe("sin conexión");
    expect(failureText({ message: "409" }, "f")).toBe("409");
    expect(failureText({ error: "not_found" }, "f")).toBe("not_found");
  });
  it("falls back when it says nothing", () => {
    expect(failureText(new Error(""), "f")).toBe("f");
    expect(failureText(undefined, "f")).toBe("f");
    expect(failureText({}, "f")).toBe("f");
  });
});
