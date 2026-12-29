import { describe, expect, it } from "vitest";
import type { ColumnOut, FieldOut, ProposalOut } from "./api";
import { badge, keyOf, touchesRules, viewed, withChange, withoutField } from "./changeSet";
import { addAddress, draftOf, rulesAddress } from "./fieldRules";
import { addOnField, removeOnField, type AddableOut } from "./dimensions";
import {
  bucketFor,
  bucketNotLayers,
  choices,
  counts,
  fromProposal,
  offered,
  offeredOwners,
  reproposed,
  withDimension,
  withoutDimension,
} from "./newTable";

const unique = (name: string): AddableOut => ({
  dimension: "uniqueness",
  kind: null,
  unavailable: null,
  validations: [
    {
      id: `MAP-${name}-unique`,
      dimension: "uniqueness",
      check: "unique",
      label: "Sin repetidos",
      alert: "Llave duplicada",
      severity: "blocking",
      detail: null,
      code: "",
    },
  ],
});

const addable = (name: string): AddableOut[] => [
  { dimension: "completeness", kind: null, unavailable: null, validations: [] },
  { dimension: "validity", kind: "email", unavailable: null, validations: [] },
  unique(name),
  { dimension: "accuracy", kind: null, unavailable: "pair", validations: [] },
];

const column = (name: string, over: Partial<ColumnOut> = {}): ColumnOut => ({
  column: name,
  field: name,
  class: "text",
  silver: "text",
  semantic: null,
  expires: false,
  key_candidate: false,
  in_key: false,
  negatives_option: false,
  negatives: false,
  roles: [
    { role: "dimension", checked: true },
    { role: "segment", checked: false },
  ],
  measures: [{ dimension: "completeness", kind: null }],
  validations: [
    {
      id: `MAP-${name}-required`,
      dimension: "completeness",
      check: "required",
      label: "No vacío",
      alert: "Vacío",
      severity: "minor",
      detail: null,
      code: "",
    },
  ],
  addable: addable(name),
  ...over,
});

const proposal = (): ProposalOut => ({
  columns: [column("Nit", { in_key: true, key_candidate: true }), column("Nombre")],
  key: ["Nit"],
  accuracy: [],
  timeliness: null,
  owners: null,
  dashboard_title: "Quality · Clientes",
  buckets: ["qd-lake", "datos-a"],
  bucket_only: null,
  files: false,
});

describe("a new table's form", () => {
  it("accepts the proposal whole and sends names only", () => {
    const s = fromProposal(proposal());
    const c = choices(s);
    expect(c.key).toEqual(["Nit"]);
    expect(c.dashboard).toBe(true);
    expect(c.columns.map((x) => x.column)).toEqual(["Nit", "Nombre"]);
    expect(c.columns[0]?.roles).toEqual(["dimension"]);
    expect(c.columns[0]?.validations).toEqual(["MAP-Nit-required"]);
    expect(c.columns[0]?.severities).toEqual({});
    expect(counts(s)).toEqual({ fields: 2, validations: 2 });
  });

  it("links an owners' field only as the proposal offers it", () => {
    // No owners' link offered (nothing registered, or no column so named):
    // nothing proposed, and a field kept from a draft is not sent.
    expect(fromProposal(proposal()).ownersField).toBeNull();
    expect(offeredOwners(proposal(), "Nombre")).toBeNull();
    const kept = { ...fromProposal(proposal()), ownersField: "Nombre" };
    expect(reproposed(kept, proposal()).ownersField).toBeNull();
    const linked: ProposalOut = {
      ...proposal(),
      owners: { directory: "asesores", proposed: "Nit", candidates: ["Nit", "Nombre"] },
    };
    expect(fromProposal(linked).ownersField).toBe("Nit");
    expect(offeredOwners(linked, "Nombre")).toBe("Nombre");
    expect(offeredOwners(linked, "Otro")).toBeNull();
    expect(offeredOwners(linked, null)).toBeNull();
  });

  it("sends the bucket chosen, qd-lake first, and keeps a fixed one", () => {
    expect(choices(fromProposal(proposal())).bucket).toBe("qd-lake");
    expect(bucketFor(proposal(), "datos-a")).toBe("datos-a");
    expect(bucketFor(proposal(), "otro")).toBe("qd-lake");
    const fixed = { ...proposal(), bucket_only: "datos-b" };
    expect(fromProposal(fixed).bucket).toBe("datos-b");
    expect(bucketFor(fixed, "datos-a")).toBe("datos-b");
  });

  it("names a files source's bucket that is not marked for layers", () => {
    expect(bucketNotLayers(proposal())).toBeUndefined();
    expect(bucketNotLayers({ ...proposal(), bucket_only: "datos-a" })).toBeUndefined();
    expect(bucketNotLayers({ ...proposal(), bucket_only: "files" })).toBe("files");
  });

  it("sends only the severities changed and leaves out unmapped columns", () => {
    const s = fromProposal(proposal());
    s.columns[1]!.mapped = false;
    s.columns[0]!.validations["MAP-Nit-required"] = "blocking";
    s.columns[0]!.description = "  Documento  ";
    const c = choices(s);
    expect(c.columns).toHaveLength(1);
    expect(c.columns[0]?.severities).toEqual({ "MAP-Nit-required": "blocking" });
    expect(c.columns[0]?.description).toBe("Documento");
  });

  it("keeps what the person wrote across a new proposal", () => {
    const s = fromProposal(proposal());
    s.columns[1]!.mapped = false;
    s.columns[1]!.description = "Nombre";
    const again = reproposed(s, proposal());
    expect(again.columns[1]?.mapped).toBe(false);
    expect(again.columns[1]?.description).toBe("Nombre");
  });
});

const field = (): FieldOut => ({
  field: "Nit",
  column: "Nit",
  silver: "text",
  semantic: null,
  description: null,
  in_key: true,
  expires: false,
  negatives: false,
  negatives_option: false,
  roles: ["dimension"],
  measures: ["completeness"],
  rules: [
    {
      id: "MAP-Nit-required",
      file: "Nit.yaml",
      check: "required",
      severity: "minor",
      dimension: "completeness",
      alert: null,
      from_map: true,
    },
  ],
  suggestions: { roles: [], measures: [], validations: [] },
  addable: addable("Nit"),
});

describe("a mapped dataset's change set", () => {
  it("replaces an equal change and cancels opposites", () => {
    let all = withChange([], { op: "describe", field: "Nit", text: "a" });
    all = withChange(all, { op: "describe", field: "Nit", text: "b" });
    expect(all).toEqual([{ op: "describe", field: "Nit", text: "b" }]);
    all = withChange(all, { op: "remove_cell", field: "Nit", dimension: "completeness" });
    all = withChange(all, { op: "add_cell", field: "Nit", dimension: "completeness" });
    expect(all).toHaveLength(1);
    expect(badge(all, "Nit")).toBe("edited");
    expect(touchesRules(all)).toBe(false);
  });

  it("forgets a field added then removed", () => {
    let all = withChange([], { op: "add_field", column: "Otra" });
    expect(badge(all, "Otra")).toBe("new");
    all = withChange(all, { op: "remove_field", field: "Otra" });
    expect(all).toEqual([]);
    all = withChange([{ op: "describe", field: "Nit", text: "x" }], {
      op: "remove_field",
      field: "Nit",
    });
    expect(all).toEqual([{ op: "remove_field", field: "Nit" }]);
    expect(badge(all, "Nit")).toBe("removed");
    expect(withoutField(all, "Nit")).toEqual([]);
  });

  it("shows a field with its pending changes", () => {
    const all = withChange(
      [
        { op: "set_severity", file: "Nit.yaml", id: "MAP-Nit-required", severity: "major" },
        { op: "set_key", fields: [] },
      ],
      { op: "remove_cell", field: "Nit", dimension: "completeness" },
    );
    const v = viewed(field(), all);
    expect(v.rules[0]?.severity).toBe("major");
    expect(v.measures).toEqual([]);
    expect(keyOf(["Nit"], all)).toEqual([]);
    expect(touchesRules(all)).toBe(true);
  });
});

describe("the export's file name", () => {
  it("is the server's, or the fallback", async () => {
    const { fileName } = await import("./exportApi");
    expect(fileName('attachment; filename="configuracion-0.1.0-cambios.zip"', "x.zip")).toBe(
      "configuracion-0.1.0-cambios.zip",
    );
    expect(fileName(null, "x.zip")).toBe("x.zip");
  });
});

describe("a mapped field's way to its rules", () => {
  const path = (a: string) => new URL(a, "https://x").pathname;
  const query = (a: string) => Object.fromEntries(new URL(a, "https://x").searchParams);

  it("opens the field's own file, with the way back to the mapping", () => {
    const a = rulesAddress("clientes naturales", field(), true);
    expect(path(a)).toBe("/quality/rules/clientes%20naturales/Nit.yaml");
    expect(query(a)).toEqual({ from: "map" });
  });

  it("opens a field with no rules on its own file, a first rule ready for who writes rules", () => {
    const none = { ...field(), rules: [] };
    expect(query(rulesAddress("asesores", none, true))).toEqual({ from: "map", add: "Nit" });
    expect(query(rulesAddress("asesores", none, false))).toEqual({ from: "map" });
    expect(path(rulesAddress("asesores", none, false))).toBe("/quality/rules/asesores/Nit.yaml");
  });

  it("opens the file holding the field's rules, at the first, when it has none of its own", () => {
    const f = field();
    const elsewhere = {
      ...f,
      rules: [{ ...f.rules[0]!, id: "R-01", file: "reglas_globales.yaml" }],
    };
    const a = rulesAddress("asesores", elsewhere, true);
    expect(path(a)).toBe("/quality/rules/asesores/reglas_globales.yaml");
    expect(query(a)).toEqual({ from: "map", rule: "R-01" });
  });

  it("adds a rule in the field's own file, unsaved, whatever rules it has elsewhere", () => {
    const a = addAddress("asesores", "CedulaAsesor")!;
    expect(path(a)).toBe("/quality/rules/asesores/CedulaAsesor.yaml");
    expect(query(a)).toEqual({ from: "map", add: "CedulaAsesor" });
    expect(addAddress("asesores", "no file")).toBeUndefined();
  });

  it("finds the newest draft of the field's own file", () => {
    const drafts = [
      { id: "b", author: "ana", file: "Nombre.yaml" },
      { id: "a", author: "ana", file: "Nit.yaml" },
      { id: "c", author: "ana" },
    ];
    expect(draftOf(drafts, "Nit")?.id).toBe("a");
    expect(draftOf(drafts, "Edad")).toBeUndefined();
  });
});

describe("a column's dimensions, chosen by the person", () => {
  it("adds a dimension the proposal lacks, with the validations it brings", () => {
    const s = fromProposal(proposal());
    const nombre = withDimension(s.columns[1]!, unique("Nombre"));
    expect(nombre.measures).toEqual(["completeness", "uniqueness"]);
    expect(nombre.validations).toEqual({
      "MAP-Nombre-required": "minor",
      "MAP-Nombre-unique": "blocking",
    });
    expect(offered(nombre).map((v) => v.id)).toEqual(["MAP-Nombre-required", "MAP-Nombre-unique"]);
    s.columns[1] = nombre;
    const c = choices(s).columns[1]!;
    expect(c.measures).toEqual(["completeness", "uniqueness"]);
    expect(c.validations).toEqual(["MAP-Nombre-required", "MAP-Nombre-unique"]);
    expect(c.severities).toEqual({ "MAP-Nombre-unique": "blocking" });
  });

  it("removes a dimension and only the validations it alone brought", () => {
    const s = fromProposal(proposal());
    const off = withoutDimension(s.columns[0]!, "completeness");
    expect(off.measures).toEqual([]);
    expect(off.validations).toEqual({});
    const back = withDimension(off, addable("Nit")[0]!);
    expect(back.validations).toEqual({ "MAP-Nit-required": "minor" });
  });

  it("keeps validity's kind and sends it", () => {
    const s = fromProposal(proposal());
    s.columns[1] = withDimension(s.columns[1]!, addable("Nombre")[1]!);
    expect(choices(s).columns[1]?.validity_kind).toBe("email");
    s.columns[1] = withoutDimension(s.columns[1], "validity");
    expect(choices(s).columns[1]?.validity_kind).toBeNull();
  });

  it("keeps the person's dimensions across a new proposal", () => {
    const s = fromProposal(proposal());
    s.columns[0] = withoutDimension(s.columns[0]!, "completeness");
    s.columns[1] = withDimension(s.columns[1]!, unique("Nombre"));
    const again = reproposed(s, proposal());
    expect(again.columns[0]?.measures).toEqual([]);
    expect(again.columns[1]?.measures).toEqual(["completeness", "uniqueness"]);
  });
});

describe("a mapped field's dimensions", () => {
  it("removes a dimension with the map's own rules of it, and adds it back", () => {
    const off = removeOnField(field(), "completeness");
    expect(off.add).toEqual([
      { op: "remove_cell", field: "Nit", dimension: "completeness" },
      { op: "remove_rule", file: "Nit.yaml", id: "MAP-Nit-required" },
    ]);
    const on = addOnField(field(), addable("Nit")[0]!);
    expect(on.add).toEqual([
      { op: "add_cell", field: "Nit", dimension: "completeness", kind: null },
    ]);
    expect(on.drop({ op: "remove_rule", file: "Nit.yaml", id: "MAP-Nit-required" })).toBe(true);
  });

  it("adds a dimension with its validations as rules", () => {
    const on = addOnField(field(), unique("Nit"));
    expect(on.add).toEqual([
      { op: "add_cell", field: "Nit", dimension: "uniqueness", kind: null },
      { op: "add_rule", field: "Nit", id: "MAP-Nit-unique" },
    ]);
    const off = removeOnField(field(), "uniqueness");
    expect(off.drop({ op: "add_rule", field: "Nit", id: "MAP-Nit-unique" })).toBe(true);
  });
});
