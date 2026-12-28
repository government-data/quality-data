// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { coreDraftTransport } from "./draftKeeper";

afterEach(() => vi.unstubAllGlobals());

function answer(status: number, body?: unknown) {
  vi.stubGlobal(
    "fetch",
    vi.fn(async () =>
      body === undefined
        ? new Response(null, { status })
        : new Response(JSON.stringify(body), { status }),
    ),
  );
}

describe("coreDraftTransport.get", () => {
  it("reads no draft from a 204 with no body", async () => {
    answer(204);
    expect(await coreDraftTransport().get("k")).toBeUndefined();
  });
  it("still reads an older core's 404 as no draft", async () => {
    answer(404, { error: "not_found" });
    expect(await coreDraftTransport().get("k")).toBeUndefined();
  });
  it("returns the draft, or a refusal's status", async () => {
    answer(200, { values: { a: 1 }, updated_at: 1, expires_at: 2 });
    expect(await coreDraftTransport().get("k")).toEqual({
      values: { a: 1 },
      updated_at: 1,
      expires_at: 2,
    });
    answer(401, { error: "unauthorized" });
    expect(await coreDraftTransport().get("k")).toBe(401);
  });
});
