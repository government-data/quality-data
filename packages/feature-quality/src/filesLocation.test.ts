import { describe, expect, it } from "vitest";
import { QualityError } from "./apiCore";
import {
  codeOfError,
  failureOf,
  failureText,
  lastLines,
  probeText,
  skippedLines,
  placeFields,
  placeMissing,
  placeOf,
  whereText,
  withPlace,
} from "./filesLocation";
import { shownFields } from "./sources";
import type { Driver } from "./api";

describe("a files source's location", () => {
  it("is the landing when it says nothing", () => {
    expect(placeOf({})).toBe("landing");
    expect(placeOf({ location: "lake" })).toBe("lake");
    expect(placeOf({ location: "s3" })).toBe("s3");
    expect(placeOf({ location: "otra" })).toBe("landing");
  });

  it("shows each place's fields only", () => {
    expect(placeFields("landing")).toEqual([]);
    expect(placeFields("lake")).toEqual(["bucket", "prefix"]);
    expect(placeFields("s3")).toContain("secret_key");
  });

  it("leaves the other places' fields out when switched", () => {
    const s3 = { description: "Entregas", location: "s3", endpoint: "https://s3.x", bucket: "b" };
    expect(withPlace(s3, "lake")).toEqual({
      description: "Entregas",
      location: "lake",
      bucket: "b",
    });
    expect(withPlace(s3, "landing")).toEqual({ description: "Entregas" });
  });

  it("asks for what the place needs, a kept key counting as set", () => {
    expect(placeMissing({}, [])).toEqual([]);
    expect(placeMissing({ location: "lake" }, [])).toEqual(["bucket"]);
    expect(placeMissing({ location: "s3", endpoint: "e", bucket: "b" }, ["access_key"])).toEqual([
      "secret_key",
    ]);
  });

  it("is not in the driver's own field list", () => {
    const files: Driver = {
      id: "files",
      engine: "trino",
      fields: [
        { key: "description", kind: "text", required: false },
        { key: "location", kind: "text", required: false },
        { key: "ca", kind: "pem", required: false },
        { key: "secret_key", kind: "secret", required: false },
      ],
    } as Driver;
    expect(shownFields(files).map((f) => f.key)).toEqual(["description"]);
  });
});

describe("what the API answers about a location", () => {
  it("says each refusal, an unknown one generally", () => {
    expect(failureOf(new QualityError(422, { error: "location_denied" }))).toBe("location_denied");
    expect(failureOf(new Error("x"))).toBe("other");
    expect(failureText("location_denied")).toContain("access key");
    expect(failureText("nope")).toBe(failureText("other"));
  });

  it("names where the files are read from", () => {
    const base = { uploads: false, waiting: false, last: null };
    expect(whereText({ ...base, location: "landing", uploads: true })).toBeUndefined();
    expect(whereText({ ...base, location: "lake", bucket: "files", prefix: "entregas/" })).toMatch(
      /files.*entregas\//,
    );
  });

  it("says the newest listing, its gone and skipped names", () => {
    expect(lastLines(null)).toHaveLength(1);
    const lines = lastLines({
      listed_at: "2026-12-22T10:00:00Z",
      counts: {
        new: 1,
        changed: 0,
        gone: 1,
        back: 0,
        unchanged: 2,
        folders: 1,
        gone_names: ["a.csv"],
      } as unknown as Record<string, never>,
      skipped: [
        { name: ".oculto", reason: "name" },
        { name: "m.parquet", reason: "format" },
      ],
    });
    expect(lines).toHaveLength(5);
    expect(lines[1]).toContain("a.csv");
    expect(lines[2]).toContain(".oculto");
    expect(lines[3]).toContain("m.parquet");
  });

  it("says a prefix with nothing under it is to be checked", () => {
    const empty = {
      listed_at: "2026-12-23T19:10:00Z",
      counts: { new: 0, changed: 0, gone: 0, back: 0, unchanged: 0 } as unknown as Record<
        string,
        never
      >,
      skipped: [],
    };
    const lines = lastLines(empty, { bucket: "files", prefix: "files/" });
    expect(lines.at(-1)).toMatch(/files\/.*files/);
    expect(lastLines(empty)).toHaveLength(1);
    expect(probeText({ objects: 0, folders: 0, more: false }, "files/")).toContain("files/");
  });

  it("names skipped objects by reason and counts those left out", () => {
    const lines = skippedLines([{ name: "a/b/c/d/e/f/g.csv", reason: "depth" }], 60);
    expect(lines[0]).toContain("a/b/c/d/e/f/g.csv");
    expect(lines[1]).toContain("59");
  });

  it("reads a failed listing's error as a code", () => {
    expect(codeOfError("the store answered 403: AccessDenied")).toBe("location_denied");
    expect(codeOfError("NoSuchBucket")).toBe("location_not_found");
    expect(codeOfError("invalid peer certificate")).toBe("location_tls");
    expect(codeOfError("connection refused")).toBe("location_unreachable");
  });
});
