import { describe, it, expect } from "vitest";
import { emptyNote, isProtected, recoveryKeys, textLines, protectionLabel, encryptionLabel, NOT_CHECKED } from "../bitlockerFormat";
import type { BitlockerVolume } from "@/types/diagnostic";

const KEY = "000011-000022-110011-220022-330033-440044-550055-660066";
const vol = (over: Partial<BitlockerVolume> = {}): BitlockerVolume => ({
  drive: "C:", protection_status: "On", encryption_percent: 100, recovery_password: KEY, protectors: ["Tpm", "RecoveryPassword"],
  volume_status: "FullyEncrypted",
  recovery_keys: [{ id: "{AAAA}", password: KEY, valid: true }, { id: "{BBBB}", password: "123", valid: false }],
  ...over,
});

describe("bitlockerFormat", () => {
  it("exporte toutes les clés avec leur identifiant", () => {
    const lines = textLines([vol()]);
    expect(lines.join("\n")).toContain("{AAAA}");
    expect(lines.join("\n")).toContain("{BBBB}");
    expect(lines.filter(l => l.includes("Clé de récupération n°"))).toHaveLength(2);
    expect(lines.some(l => l.includes("non conforme"))).toBe(true);
  });

  it("retombe sur l'ancien champ unique", () => {
    expect(recoveryKeys(vol({ recovery_keys: undefined }))).toEqual([{ id: "", password: KEY, valid: true }]);
    expect(recoveryKeys(vol({ recovery_keys: [], recovery_password: "" }))).toEqual([]);
  });

  it("ne dit jamais « non chiffré » quand la lecture a échoué", () => {
    expect(emptyNote("Accès refusé")).toBe("Lecture BitLocker impossible : Accès refusé");
    expect(emptyNote("")).toBe("Aucun volume chiffré par BitLocker");
    const failed = textLines([], "Accès refusé");
    expect(failed).toEqual(["ATTENTION : Accès refusé"]);
    expect(textLines([], "")).toEqual(["Aucun volume chiffré par BitLocker"]);
  });

  it("ne dit pas « non chiffré » si le scan n'a pas interrogé BitLocker", () => {
    expect(textLines([], "", false)).toEqual([NOT_CHECKED]);
    expect(emptyNote("", false)).toBe(NOT_CHECKED);
    expect(emptyNote(undefined, undefined)).toBe("Aucun volume chiffré par BitLocker");
  });

  it("signale un volume chiffré sans clé de récupération", () => {
    const lines = textLines([vol({ recovery_keys: [], recovery_password: "" })]);
    expect(lines.some(l => l.includes("AUCUNE"))).toBe(true);
  });

  it("libellés d'état sans valeur inventée", () => {
    expect(isProtected(vol())).toBe(true);
    expect(protectionLabel(vol({ protection_status: "Off" }))).toContain("suspendue");
    expect(protectionLabel(vol({ protection_status: "" }))).toContain("inconnu");
    expect(encryptionLabel(vol({ encryption_percent: null, volume_status: "" }))).toBe("pourcentage inconnu");
    expect(encryptionLabel(vol())).toBe("FullyEncrypted (100 %)");
  });
});
