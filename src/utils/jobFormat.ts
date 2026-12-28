/**
 * Mise en forme des opérations suivies (durées, tailles, débits).
 * Une valeur absente s'affiche « — » : rien n'est estimé à sa place.
 */

export type JobStatus = "running" | "paused" | "cancelling" | "done" | "error" | "cancelled";

export interface Job {
  id: string;
  kind: string;
  title: string;
  status: JobStatus;
  message: string;
  percent: number | null;
  bytes_done: number;
  bytes_total: number;
  items_done: number;
  items_total: number;
  speed_bps: number | null;
  eta_secs: number | null;
  elapsed_secs: number;
  started_at_ms: number;
  can_pause: boolean;
  can_cancel: boolean;
  warnings: number;
  result: string;
}

export const isFinished = (s: JobStatus): boolean => s === "done" || s === "error" || s === "cancelled";

export function formatBytes(bytes: number | null | undefined): string {
  if (bytes == null || !Number.isFinite(bytes) || bytes < 0) return "—";
  if (bytes < 1024) return `${Math.round(bytes)} o`;
  const units = ["Ko", "Mo", "Go", "To"];
  let v = bytes / 1024;
  let u = 0;
  while (v >= 1024 && u < units.length - 1) { v /= 1024; u++; }
  return `${v.toFixed(v >= 100 ? 0 : v >= 10 ? 1 : 2).replace(".", ",")} ${units[u]}`;
}

export function formatSpeed(bps: number | null | undefined): string {
  if (bps == null || !Number.isFinite(bps) || bps <= 0) return "—";
  return `${formatBytes(bps)}/s`;
}

/** 75 → « 1 min 15 s » ; 3700 → « 1 h 01 min » ; 90000 → « 1 j 1 h ». */
export function formatDuration(secs: number | null | undefined): string {
  if (secs == null || !Number.isFinite(secs) || secs < 0) return "—";
  const s = Math.round(secs);
  if (s < 60) return `${s} s`;
  if (s < 3600) return `${Math.floor(s / 60)} min ${String(s % 60).padStart(2, "0")} s`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ${String(Math.floor((s % 3600) / 60)).padStart(2, "0")} min`;
  return `${Math.floor(s / 86400)} j ${Math.floor((s % 86400) / 3600)} h`;
}

export function statusLabel(s: JobStatus): string {
  switch (s) {
    case "running": return "En cours";
    case "paused": return "En pause";
    case "cancelling": return "Arrêt en cours…";
    case "done": return "Terminé";
    case "error": return "Échec";
    case "cancelled": return "Arrêté";
  }
}

/** Texte du pourcentage : « 42,5 % », ou « — » si aucun total n'est connu. */
export function formatPercent(p: number | null | undefined): string {
  if (p == null || !Number.isFinite(p)) return "—";
  const v = Math.min(100, Math.max(0, p));
  return `${(v >= 100 ? "100" : v.toFixed(1).replace(".", ","))} %`;
}

/** « 12,4 Go sur 250 Go » si le total est connu, sinon la quantité seule, sinon vide. */
export function formatProgressAmount(job: Pick<Job, "bytes_done" | "bytes_total" | "items_done" | "items_total">): string {
  if (job.bytes_total > 0) return `${formatBytes(Math.min(job.bytes_done, job.bytes_total))} sur ${formatBytes(job.bytes_total)}`;
  if (job.bytes_done > 0) return formatBytes(job.bytes_done);
  if (job.items_total > 0) return `${job.items_done} sur ${job.items_total}`;
  return "";
}
