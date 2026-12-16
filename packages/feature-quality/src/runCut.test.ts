import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ToastAction } from "@knime-orchestador/feature-kit/ui";

// Notify.tsx is JSX (not compiled in these Node tests): its toasts are caught here.
const notify = vi.fn<(text: string, bad?: boolean, action?: ToastAction) => void>();
const warn = vi.fn<(text: string, action?: ToastAction) => void>();
vi.mock("./Notify", () => ({ notify, warn }));
const run = vi.fn();
vi.mock("./api", () => ({ cutsApi: { run } }));

const { runCut } = await import("./runCut");
const { shown, setShown } = await import("./runDialogState");

const blocked = () =>
  Object.assign(new Error("409"), { body: { outcome: "blocked", cut: "2026-12-16" } });

beforeEach(() => {
  notify.mockReset();
  warn.mockReset();
  run.mockReset();
  setShown(undefined);
});

describe("runCut's toasts", () => {
  it("a queued cut's toast opens the dataset's cuts", async () => {
    run.mockResolvedValue({ outcome: "queued", cut: "2026-12-16" });
    await runCut("asesores", "block");
    const [text, bad, action] = notify.mock.calls[0];
    expect(text).toBe("Corte 2026-12-16 en cola: se extrae y luego se evalúa.");
    expect(bad).toBe(false);
    expect(action?.label).toBe("Ver cortes");
    action!.run();
    expect(shown()).toEqual({ dataset: "asesores", tab: "cuts" });
  });

  it("today's cut kept: the toast offers replacing it, the same call as the dialog's", async () => {
    run.mockRejectedValueOnce(blocked());
    await runCut("asesores", "block");
    const [text, action] = warn.mock.calls[0];
    expect(text).toBe("El corte 2026-12-16 ya existe y no se reemplazó.");
    expect(action?.label).toBe("Reemplazarlo");

    run.mockResolvedValueOnce({ outcome: "replaced", cut: "2026-12-16" });
    action!.run();
    await vi.waitFor(() => expect(notify).toHaveBeenCalled());
    expect(run).toHaveBeenLastCalledWith("asesores", "replace");
    expect(notify.mock.calls[0][0]).toBe("Corte 2026-12-16 reemplazado: se extrae de nuevo.");
  });

  it("a replace the API refused (under way) offers no replace again", async () => {
    run.mockRejectedValueOnce(blocked());
    await runCut("asesores", "replace");
    expect(warn).toHaveBeenCalledOnce();
    expect(warn.mock.calls[0][1]).toBeUndefined();
  });
});
