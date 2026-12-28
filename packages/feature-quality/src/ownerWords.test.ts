import { setLang } from "@knime-orchestador/i18n";
import { afterEach, describe, expect, it } from "vitest";
import { DEFAULT_LABELS, ownerWords, setOwnerLabels, t } from "./i18n";

describe("the owners' words in the texts", () => {
  afterEach(() => {
    setOwnerLabels(DEFAULT_LABELS);
    setLang("es");
  });

  it("names owners by the defaults until the installation's words arrive", () => {
    setLang("es");
    expect(ownerWords().owners).toBe("responsables");
    expect(t("quality:ownerPeople.title")).toBe("Responsables");
    setLang("en");
    expect(t("quality:ownerPeople.title")).toBe("Owners");
  });

  it("takes the entity's words, the defaults where it gives none", () => {
    setOwnerLabels({ es: { owner: "asesor", owners: "asesores" }, en: { owners: "" } });
    setLang("es");
    expect(t("quality:campaigns.listCount", { count: 2 })).toBe("2 asesores");
    expect(ownerWords().group).toBe("grupo");
    setLang("en");
    expect(ownerWords().owners).toBe("owners");
  });

  it("lets a text's own values win over the words", () => {
    expect(t("quality:sources.map.ready", { dataset: "d", records: 5, count: 5 })).toContain("5");
  });
});
