/** Fichiers supprimés retrouvés dans la MFT : types et mise en forme. */

export type Chance = "excellent" | "good" | "partial" | "lost" | "unsupported";

export interface DeletedFile {
  record: number; name: string; folder: string; folder_complete: boolean; size: number;
  modified: number; created: number; chance: Chance; overwritten_percent: number; compressed: boolean; encrypted: boolean;
}
export interface ScanView {
  drive: string; files: DeletedFile[]; records_read: number; records_total: number;
  truncated: boolean; cancelled: boolean; notes: string[];
}
export interface RecoverItem { name: string; output: string; status: "ok" | "suspect" | "vide" | "echec"; detail: string }
export interface RecoverReport {
  recovered: number; suspect: number; wiped: number; failed: number; bytes: number; folder: string; items: RecoverItem[]; cancelled: boolean;
}

export const CHANCE_LABEL: Record<Chance, string> = {
  excellent: "Intact", good: "Blocs encore libres", partial: "En partie écrasé", lost: "Écrasé", unsupported: "Non pris en charge",
};
export const CHANCE_VARIANT: Record<Chance, "success" | "info" | "warning" | "danger" | "neutral"> = {
  excellent: "success", good: "info", partial: "warning", lost: "danger", unsupported: "neutral",
};
const CHANCE_ORDER: Record<Chance, number> = { excellent: 0, good: 1, partial: 2, unsupported: 3, lost: 4 };

export function chanceHint(f: DeletedFile): string {
  switch (f.chance) {
    case "excellent": return "Contenu conservé dans la table des fichiers elle-même.";
    case "good": return "Aucun de ses blocs n'a été réutilisé. Sur un SSD, le contenu peut tout de même avoir été effacé (TRIM) : vérifié après copie.";
    case "partial": return `${f.overwritten_percent.toFixed(0)} % de ses blocs ont été repris par d'autres fichiers.`;
    case "lost": return "Tous ses blocs ont été repris par d'autres fichiers, ou leur emplacement est inconnu.";
    default: return f.encrypted ? "Fichier chiffré par NTFS (EFS)." : "Fichier compressé par NTFS.";
  }
}

export function canSelect(f: DeletedFile): boolean {
  return f.chance === "excellent" || f.chance === "good" || f.chance === "partial";
}

export function sizeLabel(bytes: number): string {
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(2)} Go`;
  if (bytes >= 1e6) return `${(bytes / 1e6).toFixed(1)} Mo`;
  if (bytes >= 1e3) return `${Math.round(bytes / 1e3)} Ko`;
  return `${bytes} o`;
}

/** Date Windows (centaines de nanosecondes depuis 1601) → date lisible ; « inconnue » si absente. */
export function fileTimeLabel(ft: number): string {
  if (!ft || ft < 116_444_736_000_000_000) return "inconnue";
  const d = new Date((ft - 116_444_736_000_000_000) / 10_000);
  return Number.isNaN(d.getTime()) ? "inconnue" : d.toLocaleString("fr-FR", { dateStyle: "short", timeStyle: "short" });
}

export type SortKey = "chance" | "name" | "size" | "modified";

export function sortFiles(files: DeletedFile[], key: SortKey): DeletedFile[] {
  const out = [...files];
  switch (key) {
    case "name": return out.sort((a, b) => a.name.localeCompare(b.name, "fr"));
    case "size": return out.sort((a, b) => b.size - a.size);
    case "modified": return out.sort((a, b) => b.modified - a.modified);
    default: return out.sort((a, b) => CHANCE_ORDER[a.chance] - CHANCE_ORDER[b.chance] || b.modified - a.modified);
  }
}

export function filterFiles(files: DeletedFile[], text: string): DeletedFile[] {
  const t = text.trim().toLowerCase();
  if (!t) return files;
  return files.filter((f) => f.name.toLowerCase().includes(t) || f.folder.toLowerCase().includes(t));
}

export const STATUS_LABEL: Record<RecoverItem["status"], string> = { ok: "Récupéré", suspect: "Douteux", vide: "Vide (effacé)", echec: "Échec" };

export function reportText(r: RecoverReport, drive: string, when: string): string {
  const lines = [
    "NiTriTe — Récupération de fichiers supprimés", `Date : ${when}`, `Lecteur analysé : ${drive}`, `Dossier de destination : ${r.folder}`, "",
    `Récupérés : ${r.recovered} — Douteux : ${r.suspect} — Vides (effacés) : ${r.wiped} — Échecs : ${r.failed}${r.cancelled ? " — ARRÊTÉ avant la fin" : ""}`,
    `Volume copié : ${sizeLabel(r.bytes)}`, "",
  ];
  for (const i of r.items) lines.push(`[${STATUS_LABEL[i.status]}] ${i.name}`, `    ${i.detail}`, ...(i.output ? [`    → ${i.output}`] : []));
  return lines.join("\r\n") + "\r\n";
}
