/** Santé des disques : types et mise en forme (sans Vue). */
import { escapeHtml, htmlPage } from "@/utils/saveReport";

export interface SmartAttr {
  id: number; name: string; current: number; worst: number; threshold: number | null;
  raw: number; raw_hex: string; raw_display: string; prefail: boolean; status: "ok" | "warn" | "bad";
}
export interface NvmeHealth {
  critical_warning: number; warnings: string[]; temperature_c: number; available_spare: number; spare_threshold: number;
  percentage_used: number; data_read_gb: number; data_written_gb: number; host_read_commands: number; host_write_commands: number;
  controller_busy_minutes: number; power_cycles: number; power_on_hours: number; unsafe_shutdowns: number; media_errors: number;
  error_log_entries: number; warning_temp_minutes: number; critical_temp_minutes: number; temp_sensors: number[];
}
export interface DiskHealth {
  index: number; model: string; serial: string; firmware: string; bus: string; kind: string; size_bytes: number; removable: boolean;
  method: string; error: string; smart_supported: boolean | null; smart_enabled: boolean | null; trim_supported: boolean | null;
  sata_speed: string; temperature_c: number | null; power_on_hours: number | null; power_cycles: number | null;
  life_remaining_percent: number | null; data_written_gb: number | null; data_read_gb: number | null;
  reallocated_sectors: number | null; pending_sectors: number | null; uncorrectable_sectors: number | null; crc_errors: number | null;
  verdict_level: "ok" | "warn" | "bad" | "unknown"; verdict: string; problems: string[]; notes: string[];
  attributes: SmartAttr[]; nvme: NvmeHealth | null; trust: Trust | null;
}
export interface Trust { score: number; level: "ok" | "warn" | "bad" | "unknown"; label: string; reasons: string[] }
export type PointStatus = "ok" | "mismatch" | "read_error" | "write_error" | "restore_failed" | "skipped";
export interface CapacityResult {
  declared_bytes: number; validated_bytes: number; points: PointStatus[]; ok: number; failed: number; skipped: number;
  restore_failures: number; cancelled: boolean; verdict_level: "ok" | "bad" | "unknown"; verdict: string;
}
export interface CapacityCandidate { identity: string; number: number; name: string; size: number; confirmation: string }

export const NOT_PROVIDED = "non fourni";

export function sizeLabel(bytes: number): string {
  if (!bytes) return "taille inconnue";
  const gb = bytes / 1e9;
  return gb >= 1000 ? `${(gb / 1000).toFixed(2)} To` : `${gb.toFixed(0)} Go`;
}

export function hoursLabel(h: number | null): string {
  if (h === null) return NOT_PROVIDED;
  const years = h / 8760;
  return `${h.toLocaleString("fr-FR")} h (${years >= 1 ? `${years.toFixed(1)} ans` : `${Math.round(h / 24)} jours`})`;
}

function n(v: number | null, unit = ""): string {
  return v === null ? NOT_PROVIDED : `${v.toLocaleString("fr-FR")}${unit}`;
}

export interface Row { label: string; value: string; level?: "ok" | "warn" | "bad" }

/** Lignes de synthèse : une valeur absente est dite absente, jamais remplacée. */
export function summaryRows(d: DiskHealth): Row[] {
  const rows: Row[] = [
    { label: "Type", value: `${d.kind} — bus ${d.bus}${d.removable ? " (amovible)" : ""}` },
    { label: "Capacité", value: sizeLabel(d.size_bytes) },
    { label: "Numéro de série", value: d.serial || NOT_PROVIDED },
    { label: "Micrologiciel", value: d.firmware || NOT_PROVIDED },
    { label: "Lecture", value: d.error ? `${d.method} — ${d.error}` : d.method },
    { label: "Température", value: n(d.temperature_c, " °C"), level: d.temperature_c !== null && d.temperature_c >= (d.kind.startsWith("HDD") ? 55 : 70) ? "warn" : undefined },
    { label: "Heures de fonctionnement", value: hoursLabel(d.power_on_hours) },
    { label: "Mises sous tension", value: n(d.power_cycles) },
  ];
  if (d.kind.startsWith("SSD")) {
    rows.push({ label: "Durée de vie restante", value: n(d.life_remaining_percent, " %"), level: d.life_remaining_percent !== null && d.life_remaining_percent <= 10 ? "warn" : undefined });
  }
  if (d.data_written_gb !== null) rows.push({ label: "Total écrit", value: `${Math.round(d.data_written_gb).toLocaleString("fr-FR")} Go` });
  if (d.data_read_gb !== null) rows.push({ label: "Total lu", value: `${Math.round(d.data_read_gb).toLocaleString("fr-FR")} Go` });
  if (!d.nvme) {
    const sect = (v: number | null): Row["level"] => (v !== null && v > 0 ? "warn" : undefined);
    rows.push({ label: "Secteurs réalloués", value: n(d.reallocated_sectors), level: sect(d.reallocated_sectors) });
    rows.push({ label: "Secteurs en attente", value: n(d.pending_sectors), level: sect(d.pending_sectors) });
    rows.push({ label: "Secteurs non corrigibles", value: n(d.uncorrectable_sectors), level: sect(d.uncorrectable_sectors) });
    if (d.crc_errors !== null) rows.push({ label: "Erreurs CRC (câble)", value: n(d.crc_errors) });
    if (d.sata_speed) rows.push({ label: "Débit SATA négocié", value: d.sata_speed });
    if (d.trim_supported !== null && d.kind.startsWith("SSD")) rows.push({ label: "TRIM", value: d.trim_supported ? "pris en charge" : "non pris en charge" });
  } else {
    const h = d.nvme;
    rows.push({ label: "Réserve de blocs", value: `${h.available_spare} % (seuil ${h.spare_threshold} %)`, level: h.available_spare <= h.spare_threshold ? "warn" : undefined });
    rows.push({ label: "Durée de vie consommée", value: `${h.percentage_used} %`, level: h.percentage_used >= 90 ? "warn" : undefined });
    rows.push({ label: "Erreurs du support", value: n(h.media_errors), level: h.media_errors > 0 ? "warn" : undefined });
    rows.push({ label: "Entrées du journal d'erreurs", value: n(h.error_log_entries) });
    rows.push({ label: "Arrêts brutaux", value: n(h.unsafe_shutdowns) });
    rows.push({ label: "Temps en alerte / critique de température", value: `${h.warning_temp_minutes} / ${h.critical_temp_minutes} min` });
    if (h.temp_sensors.length) rows.push({ label: "Sondes de température", value: h.temp_sensors.map((t) => `${t} °C`).join(", ") });
  }
  return rows;
}

export const LEVEL_LABEL: Record<DiskHealth["verdict_level"], string> = { ok: "Correct", warn: "Prudence", bad: "Mauvais", unknown: "Inconnu" };
export const LEVEL_VARIANT: Record<DiskHealth["verdict_level"], "success" | "warning" | "danger" | "neutral"> = { ok: "success", warn: "warning", bad: "danger", unknown: "neutral" };

/** Niveau global : le pire des disques ; « inconnu » ne masque pas un problème réel. */
export function worstLevel(disks: DiskHealth[]): DiskHealth["verdict_level"] {
  const order = ["bad", "warn", "unknown", "ok"] as const;
  return order.find((l) => disks.some((d) => d.verdict_level === l)) ?? "unknown";
}

export function healthHtml(disks: DiskHealth[], machine: string, date: string): string {
  const e = escapeHtml;
  let body = `<h1>Santé des disques</h1><div class="sub">${e(machine)} — ${e(date)}</div>`;
  if (!disks.length) body += "<p>Aucun disque physique détecté.</p>";
  for (const d of disks) {
    body += `<h2>Disque ${d.index} — ${e(d.model || "modèle inconnu")} (${e(sizeLabel(d.size_bytes))})</h2>`;
    body += `<p class="${d.verdict_level}">${e(d.verdict)}</p>`;
    if (d.problems.length) body += `<ul>${d.problems.map((p) => `<li class="${d.verdict_level === "bad" ? "bad" : "warn"}">${e(p)}</li>`).join("")}</ul>`;
    if (d.notes.length) body += `<ul>${d.notes.map((p) => `<li>${e(p)}</li>`).join("")}</ul>`;
    body += `<div class="grid">${summaryRows(d).map((r) => `<div><span>${e(r.label)} :</span> <b class="${r.level ?? ""}">${e(r.value)}</b></div>`).join("")}</div>`;
    if (d.attributes.length) {
      body += "<table><tr><th>ID</th><th>Attribut</th><th>Actuel</th><th>Pire</th><th>Seuil</th><th>Valeur brute</th><th>Hexadécimal</th></tr>";
      for (const a of d.attributes) {
        body += `<tr class="${a.status === "ok" ? "" : a.status}"><td>${a.id}</td><td>${e(a.name)}${a.prefail ? " <small>(pré-panne)</small>" : ""}</td><td>${a.current}</td><td>${a.worst}</td><td>${a.threshold ?? "—"}</td><td>${e(a.raw_display)}</td><td><code>${a.raw_hex}</code></td></tr>`;
      }
      body += "</table>";
    }
  }
  return htmlPage("Santé des disques", body);
}
