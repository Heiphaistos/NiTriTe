import { describe, it, expect } from "vitest";
import { canSelect, chanceHint, fileTimeLabel, filterFiles, reportText, sizeLabel, sortFiles, type DeletedFile } from "@/utils/undeleteFormat";

const f = (over: Partial<DeletedFile>): DeletedFile => ({
  record: 1, name: "a.jpg", folder: "Users\\Client", folder_complete: true, size: 1000, modified: 133_500_000_000_000_000, created: 0,
  chance: "good", overwritten_percent: 0, compressed: false, encrypted: false, ...over,
});

describe("undeleteFormat", () => {
  it("les fichiers perdus ne sont pas sélectionnables", () => {
    expect(canSelect(f({ chance: "excellent" }))).toBe(true);
    expect(canSelect(f({ chance: "partial" }))).toBe(true);
    expect(canSelect(f({ chance: "lost" }))).toBe(false);
    expect(canSelect(f({ chance: "unsupported" }))).toBe(false);
  });

  it("l'état est expliqué sans promettre", () => {
    expect(chanceHint(f({ chance: "good" }))).toContain("SSD");
    expect(chanceHint(f({ chance: "partial", overwritten_percent: 37.4 }))).toContain("37 %");
    expect(chanceHint(f({ chance: "unsupported", encrypted: true }))).toContain("EFS");
  });

  it("dates et tailles : une date absente est dite inconnue", () => {
    expect(fileTimeLabel(0)).toBe("inconnue");
    expect(fileTimeLabel(133_500_000_000_000_000)).toMatch(/\d{2}\/\d{2}\/\d{4}/);
    expect(sizeLabel(700_000)).toBe("700 Ko");
    expect(sizeLabel(2_500_000_000)).toBe("2.50 Go");
  });

  it("tri par chances puis filtre sur nom ou dossier", () => {
    const list = [f({ record: 1, name: "z.doc", chance: "lost" }), f({ record: 2, name: "b.jpg", chance: "excellent", size: 5 }), f({ record: 3, name: "a.pdf", chance: "good", folder: "Factures", size: 9000 })];
    expect(sortFiles(list, "chance").map((x) => x.record)).toEqual([2, 3, 1]);
    expect(sortFiles(list, "size")[0].record).toBe(3);
    expect(sortFiles(list, "name").map((x) => x.name)).toEqual(["a.pdf", "b.jpg", "z.doc"]);
    expect(filterFiles(list, "factures").map((x) => x.record)).toEqual([3]);
    expect(filterFiles(list, " .JPG ").map((x) => x.record)).toEqual([2]);
    expect(filterFiles(list, "")).toHaveLength(3);
  });

  it("le compte rendu distingue récupéré, douteux, vide et échec", () => {
    const t = reportText({ recovered: 1, suspect: 1, wiped: 1, failed: 0, bytes: 1_700_000, folder: "E:\\Recup\\Fichiers récupérés C", cancelled: true, items: [
      { name: "a.jpg", output: "E:\\Recup\\a.jpg", status: "ok", detail: "Copié" },
      { name: "b.pdf", output: "E:\\Recup\\b.pdf", status: "suspect", detail: "contenu probablement écrasé" },
      { name: "c.png", output: "", status: "vide", detail: "TRIM" },
    ] }, "C:", "29/12/2026");
    expect(t).toContain("Récupérés : 1 — Douteux : 1 — Vides (effacés) : 1 — Échecs : 0 — ARRÊTÉ avant la fin");
    expect(t).toContain("[Douteux] b.pdf");
    expect(t).toContain("[Vide (effacé)] c.png");
    expect(t).not.toContain("→ \r\n");
  });
});
