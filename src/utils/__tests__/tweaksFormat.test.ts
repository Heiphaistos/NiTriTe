import { describe, it, expect } from "vitest";
import {
  addPreset, filterTweaks, fold, groupTweaks, isRestorePointError, restorePointDetail,
  runSummary, splitPending, wanted, type TweakView,
} from "@/utils/tweaksFormat";

function tw(p: Partial<TweakView> & { id: string }): TweakView {
  return {
    category: "Télémétrie", name: p.id, description: "", risk: "Sur", reboot: false, gaming: false,
    one_click: false, protected: false, applied: false, in_place: null, has_command: false, ...p,
  };
}

const all = [
  tw({ id: "a", name: "Désactiver la télémétrie", one_click: true }),
  tw({ id: "b", name: "Service DiagTrack", risk: "Modere", applied: true }),
  tw({ id: "c", name: "Spectre", category: "Sécurité", risk: "Avance" }),
  tw({ id: "d", name: "Spouleur", category: "Services", protected: true }),
  tw({ id: "e", name: "Déjà posé", in_place: true }),
];
const none = new Set<string>();
const base = { search: "", category: "", risks: [], state: "all" as const };

describe("tweaksFormat", () => {
  it("recherche sans accents ni casse, tous les mots requis", () => {
    expect(fold("Télémétrie")).toBe("telemetrie");
    expect(filterTweaks(all, { ...base, search: "TELEMETRIE desactiver" }, none).map((t) => t.id)).toEqual(["a"]);
    expect(filterTweaks(all, { ...base, search: "telemetrie zzz" }, none)).toEqual([]);
  });

  it("filtre par catégorie, niveau et état", () => {
    expect(filterTweaks(all, { ...base, category: "Sécurité" }, none).map((t) => t.id)).toEqual(["c"]);
    expect(filterTweaks(all, { ...base, risks: ["Modere", "Avance"] }, none).map((t) => t.id)).toEqual(["b", "c"]);
    expect(filterTweaks(all, { ...base, state: "applied" }, none).map((t) => t.id)).toEqual(["b"]);
    expect(filterTweaks(all, { ...base, state: "selected" }, new Set(["c"])).map((t) => t.id)).toEqual(["c"]);
    expect(filterTweaks(all, { ...base, state: "todo" }, none).map((t) => t.id)).toEqual(["a", "c", "d"]);
  });

  it("l'interrupteur montre l'état voulu, pas l'état actuel", () => {
    expect(wanted(all[0], none)).toBe(false);
    expect(wanted(all[0], new Set(["a"]))).toBe(true);
    expect(wanted(all[1], none)).toBe(true);
    expect(wanted(all[1], new Set(["b"]))).toBe(false);
  });

  it("sépare ce qui sera appliqué de ce qui sera annulé", () => {
    const s = splitPending(all, new Set(["a", "b"]));
    expect(s.toApply.map((t) => t.id)).toEqual(["a"]);
    expect(s.toRevert.map((t) => t.id)).toEqual(["b"]);
  });

  it("un profil n'ajoute ni avancé, ni protégé, ni déjà en place, et garde la sélection existante", () => {
    const { next, added } = addPreset(all, ["a", "b", "c", "d", "e"], new Set(["b"]));
    expect([...next].sort()).toEqual(["a", "b"]);
    expect(added).toBe(1);
  });

  it("regroupe par catégorie, sûrs d'abord", () => {
    const g = groupTweaks(all);
    expect(g.map((x) => x.category)).toEqual(["Sécurité", "Services", "Télémétrie"]);
    const tele = g[2];
    expect(tele.items.map((t) => t.risk)).toEqual(["Sur", "Sur", "Modere"]);
    expect(tele.applied).toBe(1);
  });

  it("reconnaît l'échec du point de restauration et en extrait le détail", () => {
    const m = "Erreur systeme: POINT_RESTAURATION : PowerShell (code 1) : service désactivé";
    expect(isRestorePointError(m)).toBe(true);
    expect(restorePointDetail(m)).toBe("PowerShell (code 1) : service désactivé");
    expect(isRestorePointError("autre erreur")).toBe(false);
  });

  it("résume un lot sans cacher les échecs", () => {
    const run = { restore_point: "cree", reboot_needed: false, cancelled: true, results: [
      { id: "a", name: "a", success: true, message: "" }, { id: "b", name: "b", success: false, message: "x" },
    ] };
    expect(runSummary(run, "appliqué")).toBe("1 réglage appliqué, 1 en échec (arrêté avant la fin)");
  });
});
