import { describe, expect, it, vi } from "vitest";

// The kit's components are JSX, which these Node tests do not compile: a
// stand-in tells whether the feature hands the shell the kit's Toaster.
const TOASTER = () => null;
vi.mock("@knime-orchestador/feature-kit/ui", () => ({ Toaster: TOASTER }));

describe("qualityFeature", () => {
  it("mounts the toasts its actions' outcomes are said in (Run now, saves, refusals)", async () => {
    // The module's shell renders a feature's overlay on every page; with
    // none, notify() and warn() filled a list nothing showed.
    const { qualityFeature } = await import("./index");
    const overlay = qualityFeature.overlay as unknown as {
      preload: () => Promise<{ default: unknown }>;
    };
    expect(overlay).toBeDefined();
    expect((await overlay.preload()).default).toBe(TOASTER);
  });
});
