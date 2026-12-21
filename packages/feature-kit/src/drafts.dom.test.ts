// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { draftValues, excludedNames } from "./drafts";

describe("excludedNames", () => {
  it("names the password, marked and personal fields of a form", () => {
    const form = document.createElement("form");
    form.innerHTML = `
      <input name="host" />
      <input name="bind_pw" type="password" />
      <input name="otp" autocomplete="one-time-code" />
      <input name="nit" data-personal />
      <textarea data-draft-exclude data-draft-name="notes"></textarea>
      <input type="password" />
    `;
    expect([...excludedNames(form)].sort()).toEqual(["bind_pw", "nit", "notes", "otp"]);
    expect(excludedNames(null).size).toBe(0);
  });

  it("keeps none of them in the draft", () => {
    const form = document.createElement("form");
    form.innerHTML = `<input name="bind_pw" type="password" /><input name="nit" data-personal />`;
    const kept = draftValues({ host: "h", bind_pw: "x", nit: "123" }, excludedNames(form));
    expect(kept).toEqual({ host: "h" });
  });
});
