import { afterEach, describe, expect, it, vi } from "vitest";
import { opensBi, ownersDashboard, QUALITY_DASHBOARD, qualityDashboard } from "./biLink";

describe("a dataset's dashboard in BI", () => {
  it("chooses the dataset in the dashboard's dataset filter", () => {
    const path = qualityDashboard("loans");
    expect(path.startsWith(`${QUALITY_DASHBOARD}?native_filters=`)).toBe(true);
    const value = decodeURIComponent(path.split("native_filters=")[1]);
    expect(value).toBe(
      "(NATIVE_FILTER-dataset:(extraFormData:(filters:!((col:dataset,op:IN,val:!('loans'))))," +
        "filterState:(label:'loans',validateStatus:!f,value:!('loans'))," +
        "id:NATIVE_FILTER-dataset,ownState:()))",
    );
  });

  it("opens in Government Data's frame of the BI module, so its top bar stays", () => {
    const path = qualityDashboard("loans", "bi-superset");
    expect(
      path.startsWith("/apps/bi-superset/superset/dashboard/qd-quality-es/?native_filters="),
    ).toBe(true);
  });

  it("links the owners' dashboard, in the frame when the module is known", () => {
    expect(ownersDashboard()).toBe("/bi/superset/dashboard/qd-owners-es/");
    expect(ownersDashboard("bi-superset")).toBe(
      "/apps/bi-superset/superset/dashboard/qd-owners-es/",
    );
  });

  it("escapes a name for rison and for the query", () => {
    const path = qualityDashboard("a'b!c&d");
    const query = path.split("native_filters=")[1];
    expect(query).not.toMatch(/[!'()&]/);
    expect(decodeURIComponent(query)).toContain("val:!('a!'b!!c&d')");
  });
});

describe("who may open BI", () => {
  afterEach(() => vi.unstubAllGlobals());
  const answer = (status: number, body: unknown) =>
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response(JSON.stringify(body), { status })),
    );

  it("is whoever has the BI module among their apps", async () => {
    answer(200, {
      apps: [
        { kind: "module", url: "/docs/es/" },
        { kind: "module", id: "bi-superset", url: "/bi/" },
      ],
    });
    expect(await opensBi()).toBe("bi-superset");
  });

  it("is not whoever lacks it, nor anyone when the list fails", async () => {
    answer(200, { apps: [{ kind: "app", url: "https://lake.example/bi/" }] });
    expect(await opensBi()).toBeUndefined();
    answer(500, {});
    expect(await opensBi()).toBeUndefined();
  });
});
