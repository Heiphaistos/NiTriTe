/** Clonage disque à disque : types renvoyés par le backend et mise en forme. */

export type PartKind = "efi" | "msr" | "recovery" | "basic" | "other";
export type CopyMethod = "none" | "used_clusters" | "raw" | "files";

export interface ClonePart {
  number: number; offset: number; size: number; used: number | null; fs: string; label: string;
  letter: string | null; kind: PartKind; has_windows: boolean; bitlocker: string; vol_size: number;
}
export interface CloneDisk {
  id: string; number: number; name: string; serial: string; size: number; style: string; bus: string;
  is_system: boolean; is_boot: boolean; read_only: boolean; offline: boolean; hosts_app: boolean;
  partitions: ClonePart[]; source_refusal: string | null;
}
export interface PlanPart {
  source_number: number; source_size: number; size: number; kind: PartKind; fs: string; label: string;
  letter: string | null; has_windows: boolean; method: CopyMethod; extend_after: boolean;
}
export interface ClonePlan {
  style: string; target_size: number; parts: PlanPart[]; unallocated: number; bytes_to_copy: number; warnings: string[];
}
export interface PlanView { plan: ClonePlan | null; error: string | null; confirmation: string }
export interface PartReport {
  source_number: number; label: string; method: string; size: number; bytes_copied: number; bytes_unreadable: number;
  files: number; error_count: number; errors: string[]; verified: [number, number] | null; ok: boolean; note: string;
}
export interface CloneReport {
  success: boolean; cancelled: boolean; message: string; parts: PartReport[]; boot: string; boot_ok: boolean | null;
  warnings: string[]; duration_secs: number;
}

/** Taille comme l'affichent les fabricants et Windows (Go décimaux), sans arrondi trompeur. */
export function sizeLabel(bytes: number | null | undefined): string {
  if (bytes == null) return "inconnu";
  if (bytes >= 1e12) return `${(bytes / 1e12).toFixed(2)} To`;
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(1)} Go`;
  if (bytes >= 1e6) return `${Math.round(bytes / 1e6)} Mo`;
  return `${bytes} octets`;
}

export const KIND_LABEL: Record<PartKind, string> = {
  efi: "Démarrage (EFI)", msr: "Réservée Microsoft", recovery: "Récupération", basic: "Données", other: "Autre",
};

export function partName(p: { kind: PartKind; label: string; letter: string | null; has_windows: boolean }): string {
  const base = p.has_windows ? "Windows" : KIND_LABEL[p.kind];
  const extra = [p.letter ? `${p.letter}:` : "", p.label].filter(Boolean).join(" ");
  return extra ? `${base} — ${extra}` : base;
}

export const METHOD_LABEL: Record<CopyMethod, string> = {
  none: "Recréée vide", used_clusters: "Copie exacte (blocs occupés)", raw: "Copie exacte (bloc par bloc)", files: "Fichier par fichier",
};

export function busLabel(bus: string): string {
  if (bus === "USB") return "externe USB";
  if (bus === "NVMe") return "NVMe";
  if (bus === "SATA" || bus === "ATA" || bus === "RAID") return "SATA";
  if (bus === "SD" || bus === "MMC") return "carte mémoire";
  return bus || "type inconnu";
}

export function diskLabel(d: CloneDisk): string {
  const flags = [d.is_system || d.is_boot ? "Windows en cours" : "", d.hosts_app ? "NiTriTe" : ""].filter(Boolean);
  return `Disque ${d.number} — ${d.name || "sans nom"} — ${sizeLabel(d.size)} — ${busLabel(d.bus)}${flags.length ? ` (${flags.join(", ")})` : ""}`;
}

/** Évolution de taille d'une partition, dite en clair. */
export function sizeChange(p: PlanPart): string {
  const delta = p.size - p.source_size;
  if (Math.abs(delta) < 2 * 1024 * 1024) return "inchangée";
  return delta > 0 ? `agrandie (+${sizeLabel(delta)})` : `réduite (−${sizeLabel(-delta)})`;
}

export function duration(secs: number): string {
  if (secs < 60) return `${secs} s`;
  const m = Math.round(secs / 60);
  return m < 60 ? `${m} min` : `${Math.floor(m / 60)} h ${String(m % 60).padStart(2, "0")}`;
}

export function verifiedLabel(v: [number, number] | null): string {
  if (!v) return "non relue";
  if (v[0] === 0) return "aucun échantillon comparable";
  return v[1] === 0 ? `${v[0]} échantillons relus, identiques` : `${v[1]} différence(s) sur ${v[0]} échantillons`;
}

/** Compte rendu à garder dans le dossier du client. */
export function reportText(r: CloneReport, source: string, target: string, when: string): string {
  const lines = [
    "NiTriTe — Compte rendu de clonage", `Date : ${when}`, `Source : ${source}`, `Cible : ${target}`,
    `Durée : ${duration(r.duration_secs)}`, "",
    `RÉSULTAT : ${r.cancelled ? "ARRÊTÉ" : r.success ? "RÉUSSI" : "ANOMALIES"}`, r.message, "",
    "Partitions :",
  ];
  for (const p of r.parts) {
    lines.push(`- Partition ${p.source_number}${p.label ? ` (${p.label})` : ""} — ${sizeLabel(p.size)} — ${p.method} — ${p.ok ? "OK" : "À VÉRIFIER"}`);
    if (p.bytes_copied) lines.push(`    copié : ${sizeLabel(p.bytes_copied)}${p.files ? `, ${p.files} fichiers` : ""}`);
    if (p.verified) lines.push(`    vérification : ${verifiedLabel(p.verified)}`);
    if (p.bytes_unreadable) lines.push(`    ILLISIBLE sur la source : ${sizeLabel(p.bytes_unreadable)} (remplacé par des zéros)`);
    if (p.error_count) lines.push(`    ${p.error_count} élément(s) non copié(s) :`, ...p.errors.map((e) => `      ${e}`));
    if (p.note) lines.push(`    ${p.note}`);
  }
  lines.push("", `Démarrage : ${r.boot || "—"}`);
  if (r.warnings.length) lines.push("", "Remarques :", ...r.warnings.map((w) => `- ${w}`));
  return lines.join("\r\n") + "\r\n";
}
