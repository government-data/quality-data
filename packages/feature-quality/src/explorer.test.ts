import { describe, expect, it } from "vitest";
import type { DatasetOut, ListingView, RulesOut, RuleView } from "./api";
import {
  fromUnseen,
  columnsOf,
  databaseOf,
  filterSchemas,
  findTable,
  datasetTable,
  lakeSchemas,
  lakeTables,
  readsWhat,
  newDataset,
  datasetName,
  fullName,
  inDatabase,
  readersIn,
  otherDatabases,
  propertiesPath,
  sourceSchemas,
  shownTables,
  tableVisible,
  withDatasets,
  lakeOnly,
  type TableNode,
} from "./explorer";

const col = (name: string, data_type = "VARCHAR") => ({ name, data_type });

const listing = (tables: ListingView["tables"], state: ListingView["state"] = "listed") =>
  ({ state, tables, truncated: false }) as ListingView;

const loans: DatasetOut = {
  name: "loans",
  from: { source: "core", schema: "public", table: "loans" },
  bronze: "loans",
  load: { strategy: "snapshot" },
  fields: [
    { field: "id", column: "ID", date: false },
    { field: "amount", column: "amount", date: false },
    { field: "branch", column: "branch_code", date: false },
  ],
};

const rule = (id: string, field: string | null, reads: string[]) =>
  ({ id, field, reads }) as RuleView;

const rules = (...r: RuleView[]): RulesOut =>
  ({
    commit: "c",
    mapping_reads: true,
    files: [{ file: "loans.yaml", yaml: "", rules: r, findings: [] }],
    derived: [],
  }) as RulesOut;

describe("sourceSchemas", () => {
  it("groups by schema and marks each table read or not, in any case", () => {
    const schemas = sourceSchemas(
      "core",
      listing([
        { schema: "public", name: "LOANS", columns: [] },
        { schema: "public", name: "audit", columns: [] },
        { schema: "acct", name: "ledger", columns: [] },
      ]),
      [loans],
    );
    expect(schemas.map((s) => [s.name, s.tables.map((t) => [t.name, t.mark, t.datasets])])).toEqual(
      [
        ["acct", [["ledger", "unread", []]]],
        [
          "public",
          [
            ["audit", "unread", []],
            ["LOANS", "read", ["loans"]],
          ],
        ],
      ],
    );
  });

  it("keeps a table a dataset reads and the listing lost, gone; nothing gone before a listing", () => {
    const gone = sourceSchemas("core", listing([{ schema: "public", name: "x", columns: [] }]), [
      loans,
    ]);
    expect(gone[0]!.tables.find((t) => t.name === "loans")).toMatchObject({
      mark: "gone",
      datasets: ["loans"],
    });
    expect(sourceSchemas("core", listing([], "none"), [loans])).toEqual([]);
    expect(sourceSchemas("other", listing([]), [loans])).toEqual([]);
  });
});

describe("lakeSchemas", () => {
  const byHand: DatasetOut = {
    name: "cards",
    from: null,
    bronze: "cards",
    load: { strategy: "snapshot" },
    fields: [],
  };
  const lake = listing([
    { schema: "loans_bronze", name: "loans", columns: [] },
    { schema: "cards_bronze", name: "cards", columns: [] },
    { schema: "misc", name: "raw", columns: [] },
  ]);

  it("lists only what no dataset reads: a dataset's bronze table is its node (0049)", () => {
    const schemas = lakeSchemas(lake, [loans, byHand]);
    expect(schemas.map((s) => [s.name, s.tables.map((t) => t.name)])).toEqual([["misc", ["raw"]]]);
  });

  it("still says, for a table's properties, which dataset each bronze table is", () => {
    const schemas = lakeTables(lake, [loans, byHand]);
    expect(schemas.map((s) => [s.name, s.tables.map((t) => t.datasets)])).toEqual([
      ["cards_bronze", [["cards"]]],
      ["loans_bronze", [["loans"]]],
      ["misc", [[]]],
    ]);
  });

  it("keeps each bucket's schemas apart, by its name (0112's amendment)", () => {
    const gold = listing([
      { schema: "quality_gold", name: "findings", columns: [], bucket: "qd-lake" },
      { schema: "quality_gold", name: "findings", columns: [], bucket: "datos-a" },
    ]);
    expect(lakeSchemas(gold, []).map((s) => [s.name, s.bucket, s.tables.length])).toEqual([
      ["quality_gold", "datos-a", 1],
      ["quality_gold", "qd-lake", 1],
    ]);
  });
});

describe("datasetTable", () => {
  it("is the source's table as listed, or the fields' columns when it is not listed", () => {
    const listed = listing([
      { schema: "public", name: "loans", columns: [col("loan_id", "INTEGER")] },
    ]);
    expect(datasetTable(loans, listed)).toMatchObject({ name: "loans", mark: "read" });
    const unlisted = datasetTable(loans, undefined);
    expect(unlisted.columns.map((c) => c.name)).toEqual(loans.fields.map((f) => f.column));
    expect(datasetTable(loans, listing([]))).toMatchObject({ mark: "gone", columns: [] });
    expect(readsWhat(loans)).toContain("core · ");
  });
});

describe("columnsOf", () => {
  const table: TableNode = {
    schema: "public",
    name: "loans",
    columns: [col("id", "INTEGER"), col("amount", "DECIMAL(14,2)"), col("notes")],
    datasets: ["loans"],
    mark: "read",
  };

  it("puts each rule under the columns it reads, marked with the other fields", () => {
    const { columns } = columnsOf(
      table,
      loans,
      rules(rule("id.required", "id", ["id"]), rule("amount_by_id", null, ["amount", "id"])),
    );
    const at = (name: string) => columns.find((c) => c.name === name)!;
    expect(at("id").rules).toEqual([
      { id: "id.required", file: "loans.yaml", also: [] },
      { id: "amount_by_id", file: "loans.yaml", also: ["amount"] },
    ]);
    expect(at("amount").rules).toEqual([{ id: "amount_by_id", file: "loans.yaml", also: ["id"] }]);
    expect(at("notes")).toMatchObject({ fields: [], mark: "unread", gap: false });
  });

  it("marks a field no rule checks a gap, and a column its field reads that is not there gone", () => {
    const { columns } = columnsOf(table, loans, rules());
    expect(columns.find((c) => c.name === "amount")).toMatchObject({ gap: true, mark: "read" });
    expect(columns.find((c) => c.name === "branch_code")).toMatchObject({
      fields: ["branch"],
      mark: "gone",
      dataType: undefined,
    });
  });

  it("keeps a derived field's rules apart, with the fields it comes from", () => {
    const { columns, derived } = columnsOf(
      table,
      loans,
      rules(rule("age.range", "age", ["id", "amount"])),
    );
    expect(derived).toEqual([
      {
        field: "age",
        from: ["id", "amount"],
        rules: [{ id: "age.range", file: "loans.yaml", also: [] }],
      },
    ]);
    expect(columns.flatMap((c) => c.rules)).toEqual([]);
  });
});

describe("filterSchemas", () => {
  const schemas = sourceSchemas(
    "core",
    listing([
      { schema: "public", name: "loans", columns: [col("amount")] },
      { schema: "acct", name: "ledger", columns: [col("entry")] },
    ]),
    [],
  );

  it("keeps the tables whose schema, name or a column holds every word", () => {
    expect(filterSchemas(schemas, "ACCT").map((s) => s.name)).toEqual(["acct"]);
    expect(filterSchemas(schemas, "public loans")[0]!.tables.map((t) => t.name)).toEqual(["loans"]);
    expect(filterSchemas(schemas, "amount")[0]!.tables.map((t) => t.name)).toEqual(["loans"]);
    expect(filterSchemas(schemas, "nothing")).toEqual([]);
    expect(filterSchemas(schemas, " ")).toBe(schemas);
  });
});

describe("a table's properties", () => {
  it("open at a path saying the source, or none for the lake, and the column", () => {
    expect(propertiesPath({ source: "core", schema: "public", table: "loans" })).toBe(
      "/quality/table?source=core&schema=public&table=loans",
    );
    expect(propertiesPath({ schema: "x_bronze", table: "x", column: "a b" })).toBe(
      "/quality/table?schema=x_bronze&table=x&column=a+b",
    );
    expect(
      propertiesPath({ source: "ms", database: "DMBdAgencias", schema: "dbo", table: "Asesores" }),
    ).toBe("/quality/table?source=ms&database=DMBdAgencias&schema=dbo&table=Asesores");
  });

  it("find their table in any case", () => {
    const schemas = sourceSchemas(
      "core",
      listing([{ schema: "PUBLIC", name: "Loans", columns: [] }]),
      [],
    );
    expect(findTable(schemas, "public", "loans")?.name).toBe("Loans");
    expect(findTable(schemas, "public", "cards")).toBeUndefined();
  });
});

describe("databaseOf", () => {
  it("is a server's database, or Oracle's service", () => {
    expect(databaseOf({ host: "db.example", database: "core" })).toBe("core");
    expect(databaseOf({ host: "db.example", service: "orcl" })).toBe("orcl");
    expect(databaseOf({ host: "db.example", database: "" })).toBeUndefined();
  });
});

describe("newDataset", () => {
  const table = (schema: string, name: string): TableNode => ({
    schema,
    name,
    columns: [],
    datasets: [],
    mark: "unread",
  });
  it("is the lake namespace's dataset, or one named as a source's table", () => {
    expect(newDataset(undefined, table("owners_bronze", "owners"))).toEqual({
      dataset: "owners",
      table: { table: "owners" },
    });
    expect(newDataset("core", table("dbo", "Loan Officers"))).toEqual({
      dataset: "loan_officers",
      table: { source: "core", table: "dbo.Loan Officers" },
    });
  });
  it("is none when no name would do", () => {
    expect(newDataset(undefined, table("raw", "owners"))).toBeUndefined();
    expect(newDataset("core", table("dbo", "2024"))).toBeUndefined();
  });
});

describe("full names (decision 0108)", () => {
  it("name a dataset as its table, words apart by _", () => {
    expect(datasetName("DetalladoOperaciones")).toBe("detallado_operaciones");
    expect(datasetName("ClientesNaturales")).toBe("clientes_naturales");
    expect(datasetName("clientes_juridicas")).toBe("clientes_juridicas");
    expect(datasetName("SFCReport2024")).toBe("sfc_report2024");
  });
  it("read a table by database, schema and name when the source has a database", () => {
    const t = { schema: "dbo", name: "DetalladoOperaciones" };
    expect(fullName(t, "DMTransaccional")).toBe("DMTransaccional.dbo.DetalladoOperaciones");
    expect(fullName(t)).toBe("dbo.DetalladoOperaciones");
    expect(
      newDataset(
        "sqlserver_transaccional",
        { ...t, columns: [], datasets: [], mark: "unread" },
        "DMTransaccional",
      ),
    ).toEqual({
      dataset: "detallado_operaciones",
      table: {
        source: "sqlserver_transaccional",
        table: "DMTransaccional.dbo.DetalladoOperaciones",
      },
    });
  });
});

describe("withDatasets", () => {
  const unlisted = listing([], "none");
  it("puts a dataset whose source is not listed yet under its table", () => {
    const schemas = withDatasets(sourceSchemas("core", unlisted, [loans]), "core", [loans]);
    expect(schemas).toEqual([
      {
        name: "public",
        tables: [
          {
            schema: "public",
            name: "loans",
            columns: [
              { name: "ID", data_type: "" },
              { name: "amount", data_type: "" },
              { name: "branch_code", data_type: "" },
            ],
            datasets: ["loans"],
            mark: "read",
            unknown: true,
          },
        ],
      },
    ]);
  });
  it("marks no column of a table it cannot see gone: its fields' columns, untyped", () => {
    const [schema] = withDatasets(sourceSchemas("core", unlisted, [loans]), "core", [loans]);
    const { columns } = columnsOf(schema!.tables[0]!, loans, undefined);
    expect(columns.map((c) => [c.name, c.mark, c.dataType])).toEqual([
      ["ID", "read", ""],
      ["amount", "read", ""],
      ["branch_code", "read", ""],
    ]);
  });
  it("leaves a listed dataset where the listing has it, and others' datasets out", () => {
    const listed = sourceSchemas(
      "core",
      listing([{ schema: "public", name: "loans", columns: [] }]),
      [loans],
    );
    expect(withDatasets(listed, "core", [loans])).toEqual(listed);
    expect(withDatasets([], "other", [loans])).toEqual([]);
  });
  it("adds a second dataset of the same table beside the first", () => {
    const twin = { ...loans, name: "loans_2" };
    const listed = sourceSchemas(
      "core",
      listing([{ schema: "public", name: "loans", columns: [] }]),
      [loans],
    );
    expect(withDatasets(listed, "core", [loans, twin])[0]!.tables[0]!.datasets).toEqual([
      "loans",
      "loans_2",
    ]);
  });
  it("leaves to the lake's own the datasets read from no source", () => {
    const own = { ...loans, name: "own", from: null } as unknown as DatasetOut;
    expect(lakeOnly([loans, own]).map((d) => d.name)).toEqual(["own"]);
  });
});

describe("a dataset's derived fields", () => {
  it("are every one the global rules declare, with its rules or none", () => {
    const declared = {
      ...rules(rule("R1", "edad", ["birth"])),
      derived: [
        { field: "edad", reads: ["birth"] },
        { field: "years", reads: ["opened"] },
      ],
    } as RulesOut;
    const table = datasetTable(loans);
    expect(columnsOf(table, loans, declared).derived).toEqual([
      { field: "edad", from: ["birth"], rules: [{ id: "R1", file: "loans.yaml", also: [] }] },
      { field: "years", from: ["opened"], rules: [] },
    ]);
  });
});

describe("a server's databases (decision 0108)", () => {
  const reads = (name: string, database?: string): DatasetOut => ({
    name,
    from: { source: "ms", database: database ?? null, schema: "dbo", table: name },
    bronze: name,
    silver: null,
    window_days: null,
    load: { strategy: "snapshot", overlap_days: null, reload: null, version: null },
    fields: [],
    last_cut: null,
  });
  const clients = reads("clientes", "DMTransaccional");
  const loose = reads("loose");
  const owners = reads("asesores", "DMBdAgencias");
  const all = [
    clients,
    loose,
    owners,
    { ...reads("other"), from: { ...reads("other").from!, source: "pg" } },
  ];
  it("place each dataset in the database its full name names, the source's own by default", () => {
    expect(inDatabase(all, "ms", "dmtransaccional").map((d) => d.name)).toEqual([
      "clientes",
      "loose",
    ]);
    expect(inDatabase(all, "ms", "DMTransaccional", "DMBdAgencias").map((d) => d.name)).toEqual([
      "asesores",
    ]);
    expect(inDatabase(all, "ms", "DMTransaccional", "DMTransaccional")).toEqual([]);
  });
  it("give a listing only its database's datasets, the own one named or not", () => {
    const names = (ds: DatasetOut[]) => ds.map((d) => d.name);
    expect(names(readersIn(all, "ms", "DMTransaccional", "dmtransaccional"))).toEqual([
      "clientes",
      "loose",
    ]);
    expect(names(readersIn(all, "ms", "DMTransaccional"))).toEqual(["clientes", "loose"]);
    expect(names(readersIn(all, "ms", "DMTransaccional", "DMBdAgencias"))).toEqual(["asesores"]);
  });
  it("never mark another database's table gone from the own database's listing", () => {
    const own = listing([{ schema: "dbo", name: "clientes", columns: [] }]);
    const mine = readersIn(all, "ms", "DMTransaccional");
    const tables = sourceSchemas("ms", own, mine).flatMap((s) => s.tables);
    expect(tables.find((t) => t.name === "asesores")).toBeUndefined();
    const agencias = listing([{ schema: "dbo", name: "Asesores", columns: [] }]);
    const theirs = sourceSchemas(
      "ms",
      agencias,
      readersIn(all, "ms", "DMTransaccional", "DMBdAgencias"),
    );
    expect(findTable(theirs, "dbo", "asesores")?.mark).toBe("read");
  });
  it("list the other databases found, opened or named, once each", () => {
    const found = [
      { name: "DMTransaccional", own: true, opened: true },
      { name: "DMContable", own: false, opened: false },
    ];
    expect(otherDatabases("ms", "DMTransaccional", found, all)).toEqual([
      { name: "DMBdAgencias", opened: true },
      { name: "DMContable", opened: false },
    ]);
  });
});

describe("fromUnseen", () => {
  it("keeps the datasets of a source the person may not open, not the lake's own", () => {
    const own = { ...loans, name: "own", from: undefined };
    const other = { ...loans, name: "other", from: { source: "dw", table: "t" } };
    expect(fromUnseen([loans, own, other], ["core"]).map((d) => d.name)).toEqual(["other"]);
    expect(fromUnseen([loans, own, other], ["core", "dw"])).toEqual([]);
    expect(fromUnseen([loans], []).map((d) => d.name)).toEqual(["loans"]);
  });
});

describe("a database's tables in the tree", () => {
  const table = (name: string, datasets: string[] = []): TableNode => ({
    schema: "dbo",
    name,
    columns: [],
    datasets,
    mark: datasets.length ? "read" : "unread",
  });

  it("shows every table with no filter, unmapped ones too", () => {
    expect(tableVisible({ query: "", kept: false, datasetKept: false })).toBe(true);
    expect(tableVisible({ query: " ", kept: false, datasetKept: false })).toBe(true);
  });

  it("with a filter, shows those it keeps by name or by a dataset", () => {
    expect(tableVisible({ query: "cli", kept: true, datasetKept: false })).toBe(true);
    expect(tableVisible({ query: "cli", kept: false, datasetKept: true })).toBe(true);
    expect(tableVisible({ query: "cli", kept: false, datasetKept: false })).toBe(false);
  });

  it("caps a long schema, mapped tables first, and a filter shows all it keeps", () => {
    const many = Array.from({ length: 250 }, (_, i) => table(`t${i}`));
    many.push(table("mapped", ["clients"]));
    const shown = shownTables(many, "", 100);
    expect(shown).toHaveLength(100);
    expect(shown[0].name).toBe("mapped");
    expect(shownTables(many, "", 300)).toHaveLength(251);
    expect(shownTables(many, "t", 100)).toHaveLength(251);
  });
});
