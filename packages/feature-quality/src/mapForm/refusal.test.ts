import { setLang } from "@knime-orchestador/i18n";
import { describe, expect, it } from "vitest";
import { notRegistered } from "./refusal";

describe("an owners' field the directory does not register", () => {
  it("is named with the registered ones, or says none is registered", () => {
    setLang("es");
    const text = notRegistered({ field: "Oficina", registered: ["CodAsesor", "CodigoAsesor"] });
    expect(text).toContain("«Oficina»");
    expect(text).toContain("CodAsesor, CodigoAsesor");
    expect(notRegistered({ field: "Oficina", registered: [] })).toContain("no registra campos");
    setLang("en");
    expect(notRegistered({ field: "Office", registered: ["OwnerCode"] })).toContain("“Office”");
    expect(notRegistered({})).toContain("registers no");
  });
});
