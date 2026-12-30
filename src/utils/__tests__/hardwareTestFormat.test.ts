import { describe, it, expect } from "vitest";
import { KEY_ROWS, freshEntries, keyLabel, keyboardSummary, reportText } from "@/utils/hardwareTestFormat";

describe("hardwareTestFormat", () => {
  it("libellés de touches : caractère produit, sinon position", () => {
    expect(keyLabel("KeyQ", "a")).toBe("A");
    expect(keyLabel("KeyQ")).toBe("A");
    expect(keyLabel("Semicolon")).toBe("M");
    expect(keyLabel("KeyE")).toBe("E");
    expect(keyLabel("KeyQ", "q")).toBe("Q");
    expect(keyLabel("Space", " ")).toBe("Espace");
    expect(keyLabel("F5", "F5")).toBe("F5");
    expect(keyLabel("Digit2", "é")).toBe("É");
    expect(keyLabel("ShiftLeft", "Shift")).toBe("Maj G");
  });

  it("le bilan clavier liste les touches jamais vues", () => {
    const all = KEY_ROWS.flat();
    expect(new Set(all).size).toBe(all.length);
    const s = keyboardSummary(new Set(all.filter((c) => c !== "KeyE" && c !== "Space")));
    expect(s.missing).toEqual(["KeyE", "Space"]);
    expect(s.tested).toBe(s.total - 2);
  });

  it("le compte rendu ne dit jamais « bon » pour un test non fait", () => {
    const e = freshEntries();
    expect(reportText(e, "", "29/12/2026")).toContain("Bilan : aucun test effectué.");
    e[0].state = "ok";
    e[1].state = "fault";
    e[1].note = " touche E morte ";
    e[1].detail = "82 touches vues sur 84";
    const t = reportText(e, "PC-CLIENT", "29/12/2026");
    expect(t).toContain("Poste : PC-CLIENT");
    expect(t).toContain("Clavier : DÉFAUT CONSTATÉ");
    expect(t).toContain("Remarque : touche E morte");
    expect(t).toContain("Webcam : NON TESTÉ");
    expect(t).toContain("Bilan : 1 défaut(s) constaté(s).");
    expect(t).toContain("4 test(s) non effectué(s).");
    e[1].state = "ok";
    expect(reportText(e, "", "x")).toContain("aucun défaut constaté sur les tests effectués");
  });
});
