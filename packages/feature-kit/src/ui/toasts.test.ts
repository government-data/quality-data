import { afterEach, describe, expect, it, vi } from "vitest";
import { act, dismiss, toast, toasts } from "./toasts";

afterEach(() => toasts().forEach((x) => dismiss(x.id)));

describe("toast", () => {
  it("keeps an action, and acting closes the toast before running it", () => {
    const run = vi.fn(() => expect(toasts()).toHaveLength(0));
    toast("success", "Cut queued", undefined, null, { label: "View cuts", run });
    const [x] = toasts();
    expect(x.action?.label).toBe("View cuts");
    act(x);
    expect(run).toHaveBeenCalledOnce();
    expect(toasts()).toHaveLength(0);
  });

  it("a toast without an action has none, and acting on it only closes it", () => {
    toast("warning", "Already there", undefined, null);
    const [x] = toasts();
    expect(x.action).toBeUndefined();
    act(x);
    expect(toasts()).toHaveLength(0);
  });

  it("gives its id, the same one's when it is in sight, so what it says may be closed", () => {
    const id = toast("info", "Profiling", undefined, null);
    expect(toast("info", "Profiling", undefined, null)).toBe(id);
    dismiss(id);
    expect(toasts()).toHaveLength(0);
  });
});
