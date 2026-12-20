import { describe, expect, it, vi } from "vitest";

// The overlay is JSX, which these Node tests do not compile: a stand-in
// tells whether the feature hands the shell its overlay, and the overlay's
// source whether it mounts the kit's Toaster and the map form.
const OVERLAY = () => null;
vi.mock("./Overlay", () => ({ Overlay: OVERLAY }));

describe("qualityFeature", () => {
  it("mounts the toasts its actions' outcomes are said in (Run now, saves, refusals)", async () => {
    // The module's shell renders a feature's overlay on every page; with
    // none, notify() and warn() filled a list nothing showed.
    const { qualityFeature } = await import("./index");
    const overlay = qualityFeature.overlay as unknown as {
      preload: () => Promise<{ default: unknown }>;
    };
    expect(overlay).toBeDefined();
    expect((await overlay.preload()).default).toBe(OVERLAY);
    const source = Object.values(
      import.meta.glob(["./Overlay.tsx"], { query: "?raw", import: "default", eager: true }),
    )[0] as string;
    expect(source).toContain("<Toaster />");
    expect(source).toContain("<MapFormHost />");
  });
});
