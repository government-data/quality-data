import { describe, expect, it } from "vitest";
import { QualityError } from "../apiCore";
import type { KeyCheckOut } from "./api";
import {
  checkPhase,
  followKeyCheck,
  keyAllowsPublish,
  keyVerdict,
  sameKey,
  type KeyCheckPorts,
} from "./keyCounts";
import { refusal } from "./refusal";

const counts = (repeated_keys: number, repeated_records: number, keyless = 0) => ({
  records: 1000,
  keyless,
  repeated_keys,
  repeated_records,
});

describe("a key's counts in words", () => {
  it("warns when keys repeat, naming how many and how many records they group", () => {
    const v = keyVerdict(counts(7, 15, 3));
    expect(v.summary).toContain("7 llaves repetidas");
    expect(v.summary).toContain("15 registros de 1");
    expect(v.keyless).toBe("registros sin llave completa: 3");
    expect(v.warning).toMatch(/entidades distintas quedarían unidos/);
  });

  it("does not warn for a unique key, nor speak of keyless records when there are none", () => {
    const v = keyVerdict(counts(0, 0));
    expect(v.summary).toContain("0 llaves repetidas");
    expect(v.warning).toBeUndefined();
    expect(v.keyless).toBeUndefined();
  });

  it("tells keys apart part for part", () => {
    expect(sameKey(["Nit"], ["Nit"])).toBe(true);
    expect(sameKey(["Nit", "Tipo"], ["Tipo", "Nit"])).toBe(false);
    expect(sameKey([], ["Nit"])).toBe(false);
  });
});

const out = (state: string, c?: ReturnType<typeof counts>): KeyCheckOut => ({
  state,
  error: null,
  read: "silver",
  cut: "2026-12-19",
  key: ["Nit"],
  counts: c ?? null,
});

describe("a check followed", () => {
  const ports = (states: KeyCheckOut[], wanted = () => true) => {
    const asked: string[][] = [];
    const p: KeyCheckPorts = {
      ask: (key) => {
        asked.push(key);
        return Promise.resolve({ job: "j1", read: "silver", cut: "2026-12-19" });
      },
      read: () => Promise.resolve(states.shift() ?? out("running")),
      wait: () => Promise.resolve(),
      wanted,
    };
    return { p, asked };
  };

  it("is asked once and read until done", async () => {
    const { p, asked } = ports([out("queued"), out("running"), out("done", counts(1, 2))]);
    const got = await followKeyCheck(["Nit"], p);
    expect(asked).toEqual([["Nit"]]);
    expect(got?.counts).toEqual(counts(1, 2));
  });

  it("is dropped once its key changed", async () => {
    let wanted = true;
    const { p } = ports([out("queued")], () => wanted);
    p.wait = () => {
      wanted = false;
      return Promise.resolve();
    };
    expect(await followKeyCheck(["Nit"], p)).toBeNull();
  });
});

describe("a key refused", () => {
  it("says the key is the entity's when governed", () => {
    const err = new QualityError(409, { error: "governed", detail: ["key"] });
    expect(refusal(err)).toBe("Lo fija la configuración de la entidad: Llave");
  });

  it("names a field listed twice and a keyed load left without one", () => {
    expect(refusal(new QualityError(422, { error: "key_repeated", detail: ["Nit"] }))).toBe(
      "Un campo está dos veces en la llave: Nit",
    );
    expect(refusal(new QualityError(422, { error: "key_required", detail: ["cdc"] }))).toMatch(
      /cdc necesita una llave/,
    );
  });
});

describe("a files table's key", () => {
  it("warns that the newest file wins and how many records of the sample would go", () => {
    const v = keyVerdict(counts(7, 15), true);
    expect(v.warning).toMatch(/archivo más reciente/);
    expect(v.warning).toContain(": 8.");
    expect(keyVerdict(counts(0, 0), true).warning).toBeUndefined();
  });
});

describe("Publicar and the key's check", () => {
  const done = (repeated: number): { kind: "done"; out: KeyCheckOut } => ({
    kind: "done",
    out: { state: "done", read: "source", key: ["ID"], counts: counts(repeated, repeated * 2) },
  });
  it("waits while the key just changed or its check runs", () => {
    expect(checkPhase(true, true, { kind: "idle" })).toEqual({ phase: "waiting" });
    expect(checkPhase(true, false, { kind: "checking" })).toEqual({ phase: "waiting" });
    expect(checkPhase(true, true, done(0))).toEqual({ phase: "waiting" });
    expect(keyAllowsPublish({ phase: "waiting" })).toBe(false);
    expect(keyAllowsPublish({ phase: "error" })).toBe(false);
  });
  it("goes once it ended, saying whether keys repeat, or with no key", () => {
    expect(checkPhase(false, true, { kind: "checking" })).toEqual({ phase: "none" });
    expect(checkPhase(true, false, done(0))).toEqual({ phase: "ended", repeated: false });
    expect(checkPhase(true, false, done(3))).toEqual({ phase: "ended", repeated: true });
    // A check whose run failed ended too: the form says it failed.
    const failed = { kind: "done" as const, out: { state: "failed", read: "source", key: [] } };
    expect(checkPhase(true, false, failed)).toEqual({ phase: "ended", repeated: false });
    expect(checkPhase(true, false, { kind: "error" })).toEqual({ phase: "error" });
    expect(keyAllowsPublish({ phase: "none" })).toBe(true);
    expect(keyAllowsPublish({ phase: "ended", repeated: true })).toBe(true);
  });
});
