import { describe, expect, it } from "vitest";
import { themeOf, touchesTheme } from "./theme";

describe("theme", () => {
  it("reads a stored value as the theme it names, else the system's", () => {
    expect(themeOf("light")).toBe("light");
    expect(themeOf("dark")).toBe("dark");
    expect(themeOf("")).toBe("auto");
    expect(themeOf(null)).toBe("auto");
    expect(themeOf("sepia")).toBe("auto");
  });

  it("follows a storage change of its key or of every key", () => {
    expect(touchesTheme("starlight-theme")).toBe(true);
    expect(touchesTheme(null)).toBe(true);
    expect(touchesTheme("orq.lang")).toBe(false);
  });
});
