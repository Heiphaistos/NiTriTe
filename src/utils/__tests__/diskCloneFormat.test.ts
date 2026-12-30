import { describe, it, expect } from "vitest";
import { busLabel, diskLabel, duration, partName, reportText, sizeChange, sizeLabel, verifiedLabel, type CloneDisk, type CloneReport, type PlanPart } from "@/utils/diskCloneFormat";

const disk: CloneDisk = {
  id: "1|S|1", number: 1, name: "Samsung 870", serial: "S", size: 500_107_862_016, style: "GPT", bus: "USB",
  is_system: false, is_boot: false, read_only: false, offline: false, hosts_app: false, partitions: [], source_refusal: null,
};
const part = (over: Partial<PlanPart>): PlanPart => ({
  source_number: 3, source_size: 200e9, size: 200e9, kind: "basic", fs: "NTFS", label: "", letter: "C", has_windows: true, method: "used_clusters", extend_after: false, ...over,
});

describe("diskCloneFormat", () => {
  it("tailles et durées lisibles, inconnu dit inconnu", () => {
    expect(sizeLabel(500_107_862_016)).toBe("500.1 Go");
    expect(sizeLabel(2_000_398_934_016)).toBe("2.00 To");
    expect(sizeLabel(104_857_600)).toBe("105 Mo");
    expect(sizeLabel(null)).toBe("inconnu");
    expect(duration(42)).toBe("42 s");
    expect(duration(3 * 3600 + 5 * 60)).toBe("3 h 05");
  });

  it("le disque est décrit sans ambiguïté", () => {
    expect(diskLabel(disk)).toBe("Disque 1 — Samsung 870 — 500.1 Go — externe USB");
    expect(diskLabel({ ...disk, is_system: true, bus: "NVMe" })).toContain("(Windows en cours)");
    expect(busLabel("")).toBe("type inconnu");
  });

  it("nom et évolution des partitions", () => {
    expect(partName(part({}))).toBe("Windows — C:");
    expect(partName(part({ kind: "efi", has_windows: false, letter: null }))).toBe("Démarrage (EFI)");
    expect(sizeChange(part({}))).toBe("inchangée");
    expect(sizeChange(part({ size: 450e9 }))).toBe("agrandie (+250.0 Go)");
    expect(sizeChange(part({ size: 120e9 }))).toBe("réduite (−80.0 Go)");
  });

  it("la vérification ne prétend rien quand rien n'a été relu", () => {
    expect(verifiedLabel(null)).toBe("non relue");
    expect(verifiedLabel([0, 0])).toBe("aucun échantillon comparable");
    expect(verifiedLabel([96, 0])).toBe("96 échantillons relus, identiques");
    expect(verifiedLabel([96, 2])).toBe("2 différence(s) sur 96 échantillons");
  });

  it("le compte rendu liste les anomalies", () => {
    const r: CloneReport = {
      success: false, cancelled: false, message: "Anomalies", boot: "Démarrage reconstruit", boot_ok: true, warnings: ["BitLocker"], duration_secs: 1500,
      parts: [
        { source_number: 1, label: "", method: "copie fichier par fichier", size: 104857600, bytes_copied: 30e6, bytes_unreadable: 0, files: 12, error_count: 0, errors: [], verified: null, ok: true, note: "" },
        { source_number: 3, label: "C:", method: "copie exacte des blocs occupés", size: 200e9, bytes_copied: 90e9, bytes_unreadable: 8192, files: 0, error_count: 1, errors: ["C:\\x : lecture impossible"], verified: [96, 0], ok: false, note: "Lue depuis un instantané" },
      ],
    };
    const t = reportText(r, "Disque 0", "Disque 1", "29/12/2026");
    expect(t).toContain("RÉSULTAT : ANOMALIES");
    expect(t).toContain("Partition 3 (C:) — 200.0 Go — copie exacte des blocs occupés — À VÉRIFIER");
    expect(t).toContain("ILLISIBLE sur la source : 8192 octets");
    expect(t).toContain("C:\\x : lecture impossible");
    expect(t).toContain("- BitLocker");
    expect(reportText({ ...r, cancelled: true }, "a", "b", "c")).toContain("RÉSULTAT : ARRÊTÉ");
  });
});
