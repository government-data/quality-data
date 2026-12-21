import { describe, expect, it } from "vitest";
import {
  buildDraftKey,
  DRAFT_KEY_MAX,
  draftAction,
  draftKeyPart,
  draftValues,
  stableJson,
} from "./drafts";
import { DraftKeeper, type DraftTransport, type KeptDraft } from "./draftKeeper";

/** What the core's route checks (`DraftKey::parse`). */
const CORE_KEY = /^[A-Za-z0-9._:~-]{1,200}$/;

describe("buildDraftKey", () => {
  it("joins the route, the form and the entity", () => {
    expect(buildDraftKey("/settings/mail", "mail")).toBe("settings.mail:mail");
    expect(buildDraftKey("/quality/datasets/", "map", "asesores")).toBe(
      "quality.datasets:map:asesores",
    );
    expect(buildDraftKey("/quality/sources?x=1#y", "source", "")).toBe("quality.sources:source");
    expect(buildDraftKey("/", "f")).toBe("root:f");
  });

  it("encodes every other character, so the core takes it", () => {
    expect(draftKeyPart("DMBd.dbo/Asesores")).toBe("DMBd.dbo~2FAsesores");
    expect(draftKeyPart("a:b~c d")).toBe("a~3Ab~7Ec~20d");
    expect(draftKeyPart("año")).toBe("a~C3~B1o");
    for (const entity of ["a/b", "../../x", "ñandú ü", "x?y#z", "%2F", "a:b"]) {
      const key = buildDraftKey("/quality/map", "map", entity);
      expect(key).toMatch(CORE_KEY);
      expect(key.split(":")).toHaveLength(3);
    }
  });

  it("keeps a long key under the core's limit, and apart from another", () => {
    const a = buildDraftKey("/quality/map", "map", "x".repeat(300) + "a");
    const b = buildDraftKey("/quality/map", "map", "x".repeat(300) + "b");
    expect(a.length).toBeLessThanOrEqual(DRAFT_KEY_MAX);
    expect(a).toMatch(CORE_KEY);
    expect(a).not.toBe(b);
  });
});

describe("draftValues", () => {
  it("never keeps secret-looking fields, at any depth", () => {
    const kept = draftValues({
      host: "ldap.example",
      bind_password: "x",
      password: "x",
      smtp_password: "x",
      graph_client_secret: "x",
      client_secret: "x",
      api_key: "x",
      apiKey: "x",
      token: "x",
      access_token: "x",
      credentials: { user: "u", pass: "x" },
      nested: [{ name: "n", secret: "x" }],
    });
    expect(kept).toEqual({ host: "ldap.example", nested: [{ name: "n" }] });
    expect(JSON.stringify(kept)).not.toContain('"x"');
  });

  it("leaves out the names and paths it is told", () => {
    const kept = draftValues(
      { email: "e", doc: "d", conn: { user: "u", host: "h" }, other: { user: "o" } },
      ["email", "conn.user"],
    );
    expect(kept).toEqual({ doc: "d", conn: { host: "h" }, other: { user: "o" } });
  });

  it("drops functions and undefined values", () => {
    expect(draftValues({ a: 1, f: () => 1, u: undefined })).toEqual({ a: 1 });
  });
});

describe("draftAction", () => {
  it("saves a changed form, once", () => {
    expect(draftAction("b", "a", undefined)).toBe("save");
    expect(draftAction("b", "a", "b")).toBe("none");
    expect(draftAction("c", "a", "b")).toBe("save");
  });

  it("forgets a draft of a form back as loaded", () => {
    expect(draftAction("a", "a", undefined)).toBe("none");
    expect(draftAction("a", "a", "b")).toBe("delete");
  });

  it("compares objects whatever their keys' order", () => {
    expect(stableJson({ b: 1, a: { d: 2, c: 3 } })).toBe(stableJson({ a: { c: 3, d: 2 }, b: 1 }));
  });
});

/** A core in memory, and the calls it got. */
function fakeCore(status = 204) {
  const kept = new Map<string, KeptDraft>();
  const calls: string[] = [];
  const transport: DraftTransport = {
    async get(key) {
      calls.push(`GET ${key}`);
      return kept.get(key);
    },
    async put(key, values) {
      calls.push(`PUT ${key} ${JSON.stringify(values)}`);
      if (status < 400) kept.set(key, { values, updated_at: 1, expires_at: 2 });
      return status;
    },
    async remove(key) {
      calls.push(`DELETE ${key}`);
      kept.delete(key);
      return status === 401 ? 401 : 204;
    },
  };
  return { kept, calls, transport };
}

/** A debounce clock run by hand. */
function manualClock() {
  let next: (() => void) | undefined;
  let scheduled = 0;
  return {
    schedule: (run: () => void) => {
      next = run;
      scheduled++;
      return scheduled;
    },
    cancel: () => {
      next = undefined;
    },
    fire: () => {
      const run = next;
      next = undefined;
      run?.();
    },
    get pending() {
      return next !== undefined;
    },
  };
}

const settle = () => new Promise((r) => setTimeout(r, 0));

describe("DraftKeeper", () => {
  function setup(status = 204) {
    const core = fakeCore(status);
    const clock = manualClock();
    const form: Record<string, unknown> = { host: "a", bind_password: "" };
    const keeper = new DraftKeeper("settings.ldap:ldap", {
      transport: core.transport,
      current: () => form,
      exclude: () => [],
      schedule: clock.schedule,
      cancel: clock.cancel,
    });
    return { core, clock, form, keeper };
  }

  it("saves once the edits stop, without the secret", async () => {
    const { core, clock, form, keeper } = setup();
    keeper.touch();
    expect(clock.pending).toBe(false); // not started: nothing to compare with
    keeper.start();
    form.host = "b";
    form.bind_password = "s3cret";
    keeper.touch();
    keeper.touch();
    expect(core.calls).toEqual([]);
    clock.fire();
    await settle();
    expect(core.calls).toEqual(['PUT settings.ldap:ldap {"host":"b"}']);
    // Nothing changed since: no second save.
    keeper.touch();
    clock.fire();
    await settle();
    expect(core.calls).toHaveLength(1);
  });

  it("forgets the draft when the form is back as loaded", async () => {
    const { core, clock, form, keeper } = setup();
    keeper.start();
    form.host = "b";
    keeper.touch();
    clock.fire();
    await settle();
    form.host = "a";
    keeper.touch();
    clock.fire();
    await settle();
    expect(core.calls.at(-1)).toBe("DELETE settings.ldap:ldap");
  });

  it("drops a save answered 401 and sends nothing more", async () => {
    const { core, clock, form, keeper } = setup(401);
    keeper.start();
    form.host = "b";
    keeper.touch();
    clock.fire();
    await settle();
    form.host = "c";
    keeper.touch();
    expect(clock.pending).toBe(false);
    expect(await keeper.flush()).toBe("none");
    expect(core.calls).toHaveLength(1);
  });

  it("offers a kept draft, but not one the form shows already", async () => {
    const { core, form, keeper } = setup();
    keeper.start();
    core.kept.set("settings.ldap:ldap", { values: { host: "z" }, updated_at: 1, expires_at: 2 });
    expect((await keeper.find())?.values).toEqual({ host: "z" });
    core.kept.set("settings.ldap:ldap", {
      values: { host: form.host },
      updated_at: 1,
      expires_at: 2,
    });
    expect(await keeper.find()).toBeUndefined();
    expect(core.kept.size).toBe(0);
  });

  it("forgets the draft when the form is saved or cancelled", async () => {
    const { core, clock, form, keeper } = setup();
    keeper.start();
    form.host = "b";
    keeper.touch();
    expect(clock.pending).toBe(true);
    await keeper.forget();
    expect(clock.pending).toBe(false);
    expect(core.calls).toEqual(["DELETE settings.ldap:ldap"]);
    // The saved values are the new baseline: no draft for them.
    keeper.touch();
    clock.fire();
    await settle();
    expect(core.calls).toHaveLength(1);
  });
});
