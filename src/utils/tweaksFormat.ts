/** Réglages Windows réversibles : types et logique d'affichage (sans Vue). */

export type TweakRisk = "Sur" | "Modere" | "Avance";

export interface TweakView {
  id: string;
  category: string;
  name: string;
  description: string;
  risk: TweakRisk;
  reboot: boolean;
  gaming: boolean;
  one_click: boolean;
  protected: boolean;
  applied: boolean;
  in_place: boolean | null;
  has_command: boolean;
}

export interface TweaksOverview { build: number; state_file: string; tweaks: TweakView[] }
export interface TweakPreview { id: string; name: string; risk: TweakRisk; reboot: boolean; lines: string[] }
export interface TweakOutcome { id: string; name: string; success: boolean; message: string }
export interface TweaksRun { restore_point: string; results: TweakOutcome[]; reboot_needed: boolean; cancelled: boolean }

export const RESTORE_POINT_ERROR = "POINT_RESTAURATION";

export const RISK_LABEL: Record<TweakRisk, string> = { Sur: "Sûr", Modere: "Modéré", Avance: "Avancé" };
export const RISK_HINT: Record<TweakRisk, string> = {
  Sur: "Sans effet gênant connu",
  Modere: "Effet visible ou à connaître avant d'appliquer",
  Avance: "À utiliser en connaissance de cause, jamais dans un profil",
};
export const RISK_VARIANT: Record<TweakRisk, "success" | "warning" | "danger"> = { Sur: "success", Modere: "warning", Avance: "danger" };

export type StateFilter = "all" | "applied" | "selected" | "todo";

export interface TweakFilter { search: string; category: string; risks: TweakRisk[]; state: StateFilter }

/** Sans accents ni casse, pour que « telemetrie » trouve « Télémétrie ». */
export function fold(s: string): string {
  return s.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase();
}

/** État voulu après application de la sélection. */
export function wanted(t: TweakView, pending: ReadonlySet<string>): boolean {
  return pending.has(t.id) ? !t.applied : t.applied;
}

export function filterTweaks(all: TweakView[], f: TweakFilter, pending: ReadonlySet<string>): TweakView[] {
  const words = fold(f.search).split(/\s+/).filter(Boolean);
  return all.filter((t) => {
    if (f.category && t.category !== f.category) return false;
    if (f.risks.length > 0 && !f.risks.includes(t.risk)) return false;
    if (f.state === "applied" && !t.applied) return false;
    if (f.state === "selected" && !pending.has(t.id)) return false;
    if (f.state === "todo" && (t.applied || t.in_place === true)) return false;
    if (words.length === 0) return true;
    const hay = fold(`${t.name} ${t.description} ${t.category} ${t.id}`);
    return words.every((w) => hay.includes(w));
  });
}

export interface TweakGroup { category: string; items: TweakView[]; applied: number }

/** Regroupe par catégorie, catégories et réglages triés (ordre français). */
export function groupTweaks(list: TweakView[]): TweakGroup[] {
  const map = new Map<string, TweakView[]>();
  for (const t of list) {
    const g = map.get(t.category);
    if (g) g.push(t);
    else map.set(t.category, [t]);
  }
  const order: Record<TweakRisk, number> = { Sur: 0, Modere: 1, Avance: 2 };
  return [...map.entries()]
    .sort((a, b) => a[0].localeCompare(b[0], "fr"))
    .map(([category, items]) => ({
      category,
      items: items.slice().sort((a, b) => order[a.risk] - order[b.risk] || a.name.localeCompare(b.name, "fr")),
      applied: items.filter((t) => t.applied).length,
    }));
}

export interface PendingSplit { toApply: TweakView[]; toRevert: TweakView[] }

export function splitPending(all: TweakView[], pending: ReadonlySet<string>): PendingSplit {
  const sel = all.filter((t) => pending.has(t.id));
  return { toApply: sel.filter((t) => !t.applied), toRevert: sel.filter((t) => t.applied) };
}

/**
 * Ajoute un profil à la sélection : uniquement des réglages pas encore
 * appliqués, jamais un réglage avancé ou protégé, et sans jamais retirer ce
 * que l'utilisateur a déjà coché (y compris une annulation en attente).
 */
export function addPreset(all: TweakView[], ids: string[], pending: ReadonlySet<string>): { next: Set<string>; added: number } {
  const next = new Set(pending);
  let added = 0;
  const wantedIds = new Set(ids);
  for (const t of all) {
    if (!wantedIds.has(t.id) || t.applied || t.protected || t.risk === "Avance" || t.in_place === true) continue;
    if (!next.has(t.id)) {
      next.add(t.id);
      added++;
    }
  }
  return { next, added };
}

export function isRestorePointError(message: string): boolean {
  return message.includes(RESTORE_POINT_ERROR);
}

/** Message d'échec du point de restauration, sans le préfixe technique. */
export function restorePointDetail(message: string): string {
  const i = message.indexOf(RESTORE_POINT_ERROR);
  return i < 0 ? message : message.slice(i + RESTORE_POINT_ERROR.length).replace(/^\s*:\s*/, "").trim();
}

export function runSummary(run: TweaksRun, verb: "appliqué" | "annulé"): string {
  const ok = run.results.filter((r) => r.success).length;
  const ko = run.results.length - ok;
  let s = `${ok} réglage${ok > 1 ? "s" : ""} ${verb}${ok > 1 ? "s" : ""}`;
  if (ko > 0) s += `, ${ko} en échec`;
  if (run.cancelled) s += " (arrêté avant la fin)";
  return s;
}
