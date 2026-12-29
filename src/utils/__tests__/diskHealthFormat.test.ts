import { describe, it, expect } from "vitest";
import { healthHtml, hoursLabel, sizeLabel, summaryRows, worstLevel, NOT_PROVIDED, type DiskHealth } from "@/utils/diskHealthFormat";

function disk(p: Partial<DiskHealth>): DiskHealth {
  return {
    index: 0, model: "Disque", serial: "", firmware: "", bus: "SATA", kind: "HDD (7200 tr/min)", size_bytes: 1e12, removable: false,
    method: "SMART (ATA)", error: "", smart_supported: true, smart_enabled: true, trim_supported: null, sata_speed: "6 Gbit/s",
    temperature_c: 35, power_on_hours: 8760, power_cycles: 100, life_remaining_percent: null, data_written_gb: null, data_read_gb: null,
    reallocated_sectors: 0, pending_sectors: 0, uncorrectable_sectors: 0, crc_errors: 0, verdict_level: "ok", verdict: "Correct", problems: [], notes: [],
    attributes: [], nvme: null, trust: null, ...p,
  };
}

describe("diskHealthFormat", () => {
  it("met en forme tailles et durées", () => {
    expect(sizeLabel(1e12)).toBe("1.00 To");
    expect(sizeLabel(500e9)).toBe("500 Go");
    expect(sizeLabel(0)).toBe("taille inconnue");
    expect(hoursLabel(8760)).toContain("1.0 ans");
    expect(hoursLabel(48)).toContain("2 jours");
    expect(hoursLabel(null)).toBe(NOT_PROVIDED);
  });

  it("une valeur absente est dite absente, jamais zéro", () => {
    const rows = summaryRows(disk({ temperature_c: null, reallocated_sectors: null, serial: "" }));
    const get = (l: string) => rows.find((r) => r.label === l)?.value;
    expect(get("Température")).toBe(NOT_PROVIDED);
    expect(get("Secteurs réalloués")).toBe(NOT_PROVIDED);
    expect(get("Numéro de série")).toBe(NOT_PROVIDED);
  });

  it("signale les secteurs défectueux et n'affiche l'usure que pour un SSD", () => {
    const hdd = summaryRows(disk({ reallocated_sectors: 12 }));
    expect(hdd.find((r) => r.label === "Secteurs réalloués")?.level).toBe("warn");
    expect(hdd.some((r) => r.label === "Durée de vie restante")).toBe(false);
    const ssd = summaryRows(disk({ kind: "SSD", life_remaining_percent: 7, trim_supported: true }));
    expect(ssd.find((r) => r.label === "Durée de vie restante")?.level).toBe("warn");
    expect(ssd.find((r) => r.label === "TRIM")?.value).toBe("pris en charge");
  });

  it("le pire disque donne le niveau global, et inconnu ne masque pas un problème", () => {
    expect(worstLevel([disk({}), disk({ verdict_level: "warn" })])).toBe("warn");
    expect(worstLevel([disk({ verdict_level: "unknown" }), disk({ verdict_level: "bad" })])).toBe("bad");
    expect(worstLevel([disk({}), disk({ verdict_level: "unknown" })])).toBe("unknown");
    expect(worstLevel([])).toBe("unknown");
  });

  it("le rapport HTML échappe les textes et liste les attributs", () => {
    const html = healthHtml([disk({ model: "A<b>", verdict_level: "warn", verdict: "Prudence", problems: ["12 secteur(s)"], attributes: [
      { id: 5, name: "Secteurs réalloués", current: 199, worst: 199, threshold: 140, raw: 12, raw_hex: "00000000000C", raw_display: "12", prefail: true, status: "warn" },
    ] })], "PC-CLIENT", "29/12/2026");
    expect(html).toContain("A&lt;b&gt;");
    expect(html).not.toContain("A<b>");
    expect(html).toContain("00000000000C");
    expect(html).toContain('<tr class="warn">');
    expect(html).toContain("PC-CLIENT");
  });
});
