import { describe, expect, it } from "vitest";
import { noCatalog, QualityError, type Driver } from "./api";
import {
  deletedText,
  deleteRefusal,
  draftFields,
  driverLabel,
  fieldLabel,
  filterTables,
  missing,
  refusalText,
  sameEngineText,
  saveRefusal,
  shownFields,
  sourceBody,
  tableRef,
  validName,
} from "./sources";

const postgres: Driver = {
  id: "postgres",
  engine: "trino",
  default_port: 5432,
  fields: [
    { key: "host", kind: "text", required: true },
    { key: "port", kind: "port", required: false },
    { key: "database", kind: "text", required: true },
    { key: "user", kind: "secret", required: true },
    { key: "password", kind: "secret", required: true },
  ],
};

describe("sourceBody", () => {
  it("splits the form by the driver, leaving empty secrets out to keep them", () => {
    const body = sourceBody(postgres, {
      host: " db.example ",
      database: "core",
      user: "reader",
      password: "",
      port: "",
    });
    expect(body).toEqual({
      driver: "postgres",
      fields: { host: "db.example", database: "core" },
      secrets: { user: "reader" },
    });
  });
});

describe("an optional flag", () => {
  const sqlserver: Driver = {
    ...postgres,
    id: "sqlserver",
    fields: [
      ...postgres.fields,
      { key: "trust_server_certificate", kind: "flag", required: false },
    ],
  };
  it("is sent only when set, so off is left out", () => {
    const base = { host: "db", database: "core", user: "reader", password: "synthetic" };
    expect(sourceBody(sqlserver, base).fields).toEqual({ host: "db", database: "core" });
    expect(sourceBody(sqlserver, { ...base, trust_server_certificate: "true" }).fields).toEqual({
      host: "db",
      database: "core",
      trust_server_certificate: "true",
    });
    expect(missing(sqlserver, base, [])).toEqual([]);
  });
});

describe("missing", () => {
  it("names the required fields still empty, but not a secret already set", () => {
    expect(missing(postgres, { host: "db" }, ["user", "password"])).toEqual(["database"]);
    expect(missing(postgres, { host: "db", database: "core" }, [])).toEqual(["user", "password"]);
  });
});

describe("names and refusals", () => {
  it("takes what a mapping may call a source", () => {
    expect(validName("core_2")).toBe(true);
    expect(validName("Core")).toBe(false);
    expect(validName("2core")).toBe(false);
  });

  it("says each refusal in the person's language, with its field", () => {
    expect(refusalText({ code: "missing", field: "password" })).toContain("Contraseña");
    expect(refusalText({ code: "something_new" })).not.toBe("");
  });

  it("says which datasets keep a source from being deleted", () => {
    const inUse = new QualityError(409, { datasets: ["loans", "clients"] });
    expect(deleteRefusal(inUse)).toContain("loans, clients");
    expect(deleteRefusal(new QualityError(502, null))).toBe(deleteRefusal(new Error("x")));
  });

  it("tells no catalog from a catalog that does not answer", () => {
    const none = new QualityError(503, { error: "catalog_not_configured" });
    const failing = new QualityError(503, { error: "catalog_unavailable" });
    expect(noCatalog(none)).toBe(true);
    expect(noCatalog(failing)).toBe(false);
    expect(noCatalog(new Error("x"))).toBe(false);
    expect(deleteRefusal(none)).not.toBe(deleteRefusal(failing));
  });
});

describe("filterTables", () => {
  const tables = [
    { schema: "public", name: "clients", columns: [] },
    { schema: "loans", name: "credits", columns: [] },
    { schema: "loans", name: "client_guarantees", columns: [] },
  ];

  it("keeps every table for an empty search", () => {
    expect(filterTables(tables, "  ")).toEqual(tables);
  });

  it("matches every word against schema.name, any case", () => {
    expect(filterTables(tables, "CLIENT").map(tableRef)).toEqual([
      "public.clients",
      "loans.client_guarantees",
    ]);
    expect(filterTables(tables, "loans client").map(tableRef)).toEqual(["loans.client_guarantees"]);
    expect(filterTables(tables, "nothing")).toEqual([]);
  });
});

describe("a deleted files source", () => {
  it("says whether its lake objects are gone or still being removed", () => {
    const lake = (state: string) => ({
      lake: { source: "entregas", lake: state, objects_removed: 12 },
    });
    expect(deletedText("entregas", lake("done"))).toContain("12");
    expect(deletedText("entregas", lake("pending"))).toContain("cada minuto");
    expect(deletedText("pg", undefined)).toBe("Fuente pg eliminada.");
  });

  it("says a name typed wrong", () => {
    expect(deleteRefusal(new QualityError(422, { error: "confirm" }))).toContain("nombre escrito");
  });
});

describe("draftFields", () => {
  it("keeps no credential of the driver in a draft", () => {
    const kept = draftFields(postgres, {
      host: "db.example",
      port: "5433",
      user: "reader",
      password: "not-kept",
      stray: "x",
    });
    expect(kept).toEqual({ host: "db.example", port: "5433" });
    expect(draftFields(undefined, { host: "h" })).toEqual({});
  });
});

describe("a files source in the form", () => {
  const files: Driver = {
    id: "files",
    engine: "trino",
    default_port: null,
    fields: [
      { key: "description", kind: "text", required: false },
      { key: "retention_days", kind: "port", required: false },
    ],
  };

  it("names the driver by what it is, the servers by product and engine", () => {
    expect(driverLabel(files)).toBe("Archivos (CSV, TXT, Excel)");
    expect(driverLabel(postgres)).toBe("PostgreSQL · Lectura con Trino");
    expect(driverLabel({ ...postgres, id: "duck" })).toBe("duck · Lectura con Trino");
  });

  it("labels its fields and hides the retention nothing applies yet", () => {
    expect(fieldLabel("description")).toBe("Descripción");
    expect(shownFields(files).map((f) => f.key)).toEqual(["description"]);
    expect(shownFields(postgres)).toEqual(postgres.fields);
  });

  it("still sends a stored retention back on save", () => {
    const body = sourceBody(files, { description: "Entregas", retention_days: "90" });
    expect(body.fields).toEqual({ description: "Entregas", retention_days: "90" });
  });
});

describe("a source on a server another source links", () => {
  it("names the server and the source to open", () => {
    const why = saveRefusal(
      new QualityError(409, {
        error: "source_host_taken",
        source: "sqlserver",
        server: "10.80.0.1:1433",
      }),
    );
    expect(why.taken).toEqual({ source: "sqlserver", server: "10.80.0.1:1433" });
    expect(why.text).toBe(
      "El servidor 10.80.0.1:1433 ya está vinculado en la fuente «sqlserver». Agregar sus bases desde esa fuente.",
    );
    expect(saveRefusal(new QualityError(409, { error: "source_deleting" })).taken).toBeUndefined();
  });
});

describe("a source that reaches the engine another source reaches", () => {
  const agencias = {
    name: "agencias",
    driver: "sqlserver",
    engine: "SQLSRV01",
    same_engine_as: ["sqlserver"],
  };

  it("warns, naming the other source and the engine", () => {
    expect(sameEngineText(agencias)).toBe(
      "La fuente «agencias» llega al mismo motor que «sqlserver» (SQLSRV01). Conviene agregar sus bases desde «sqlserver».",
    );
    expect(sameEngineText(agencias, true)).toBe("Mismo motor que «sqlserver»");
  });

  it("does not ask to add databases where a source reads one", () => {
    const my = { ...agencias, driver: "mysql", same_engine_as: ["a", "b"] };
    expect(sameEngineText(my)).toBe(
      "La fuente «agencias» llega al mismo motor que «a», «b» (SQLSRV01). Conviene revisar si las dos deben existir.",
    );
  });

  it("tells PostgreSQL's same database, on its server or a replica", () => {
    const pg = { ...agencias, driver: "postgres", engine: "pg01/app" };
    expect(sameEngineText(pg)).toBe(
      "La fuente «agencias» lee la misma base que «sqlserver» (pg01/app): el mismo servidor o una réplica suya. Conviene revisar si las dos deben existir.",
    );
    expect(sameEngineText(pg, true)).toBe("Misma base que «sqlserver»");
  });

  it("says nothing when it shares its engine with no source the person sees", () => {
    expect(sameEngineText({ ...agencias, same_engine_as: [] })).toBeUndefined();
    expect(sameEngineText({ name: "x", driver: "sqlserver", same_engine_as: [] })).toBeUndefined();
  });
});
