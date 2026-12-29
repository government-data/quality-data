import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { engineSettled, followEngine } from "./engineFollow";

describe("engineSettled", () => {
  const list = [
    { name: "a", driver: "sqlserver", same_engine_as: [] },
    { name: "b", driver: "sqlserver", engine: "SRV01", same_engine_as: [] },
    { name: "f", driver: "files", same_engine_as: [] },
  ];
  it("waits for a SQL source's engine, not a files source's", () => {
    expect(engineSettled(list, "a")).toBe(false);
    expect(engineSettled(list, "b")).toBe(true);
    expect(engineSettled(list, "f")).toBe(true);
    expect(engineSettled(list, "gone")).toBe(true);
    expect(engineSettled(list)).toBe(false);
    expect(engineSettled(undefined, "a")).toBe(false);
  });
});

describe("followEngine", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("reads again until the engine is known", async () => {
    const said: { engine?: string } = {};
    const refetch = vi.fn(async () => [
      { name: "a", driver: "sqlserver", engine: said.engine, same_engine_as: [] },
    ]);
    followEngine(refetch, "a", 10, 1000);
    await vi.advanceTimersByTimeAsync(25);
    expect(refetch).toHaveBeenCalledTimes(2);
    said.engine = "SRV01";
    await vi.advanceTimersByTimeAsync(10);
    await vi.advanceTimersByTimeAsync(50);
    expect(refetch).toHaveBeenCalledTimes(3);
  });

  it("stops after its time, or when told", async () => {
    const refetch = vi.fn(async () => undefined);
    followEngine(refetch, undefined, 10, 30);
    await vi.advanceTimersByTimeAsync(100);
    expect(refetch).toHaveBeenCalledTimes(3);
    const other = vi.fn(async () => undefined);
    const stop = followEngine(other, "a", 10, 1000);
    await vi.advanceTimersByTimeAsync(10);
    stop();
    await vi.advanceTimersByTimeAsync(100);
    expect(other).toHaveBeenCalledTimes(1);
  });
});
