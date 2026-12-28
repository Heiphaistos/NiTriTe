import type { BatteryDetailed } from "@/types/diagnostic";

/**
 * Fiche batterie pour tous les exports : mêmes lignes, mêmes libellés.
 * Une valeur que la batterie ne communique pas est écrite « non communiqué »,
 * jamais 0 ni 100 %.
 */

const NC = "non communiqué";
const fr = (n: number, digits = 0) => n.toFixed(digits).replace(".", ",");
const mwh = (v: number | null | undefined) => (v != null && v > 0 ? `${v.toLocaleString("fr-FR")} mWh` : NC);
const mins = (m: number | null | undefined) =>
  m == null ? null : m >= 60 ? `${Math.floor(m / 60)} h ${String(m % 60).padStart(2, "0")} min` : `${m} min`;

export function healthLabel(b: Pick<BatteryDetailed, "battery_health_percent">): string {
  return b.battery_health_percent != null ? `${fr(b.battery_health_percent, 1)} %` : "non mesurable";
}

/** Niveau de la pastille de santé pour les exports HTML. */
export function healthLevel(b: Pick<BatteryDetailed, "battery_health_percent">): "success" | "warning" | "danger" | "neutral" {
  const h = b.battery_health_percent;
  if (h == null) return "neutral";
  return h >= 80 ? "success" : h >= 60 ? "warning" : "danger";
}

/** Toutes les lignes de la fiche, dans l'ordre d'affichage. */
export function batteryRows(b: BatteryDetailed): [string, string][] {
  const rows: [string, string][] = [
    ["Nom", b.name || NC],
    ["Diagnostic", b.verdict || NC],
    ["Conseil", b.advice || NC],
    ["Statut", b.status || NC],
    ["Charge", `${b.estimated_charge_remaining} %`],
    ["Autonomie", b.estimated_run_time || NC],
    ["Santé", healthLabel(b)],
    ["Usure", b.wear_percent != null && b.wear_mwh != null ? `${fr(b.wear_percent, 1)} % (${b.wear_mwh.toLocaleString("fr-FR")} mWh perdus)` : "non mesurable"],
    ["Capacité de conception", mwh(b.design_capacity)],
    ["Capacité à pleine charge", mwh(b.full_charge_capacity)],
    ["Capacité restante", mwh(b.remaining_capacity_mwh)],
    ["Cycles de charge", b.cycle_count != null ? String(b.cycle_count) : NC],
    ["Tension", b.voltage_mv != null ? `${fr(b.voltage_mv / 1000, 2)} V` : NC],
  ];
  if (b.charge_rate_mw != null) rows.push(["Puissance de charge", `${fr(b.charge_rate_mw / 1000, 1)} W`]);
  if (b.discharge_rate_mw != null) rows.push(["Consommation", `${fr(b.discharge_rate_mw / 1000, 1)} W`]);
  const full = mins(b.full_runtime_min);
  if (full) rows.push(["Autonomie d'une charge complète", `${full} (à la consommation relevée)`]);
  rows.push(
    ["Chimie", b.chemistry || NC],
    ["Fabricant", b.manufacturer || NC],
    ["Numéro de série", b.serial_number || NC],
    ["Date de fabrication", b.manufacture_date || NC],
  );
  return rows;
}

/** Alertes à remonter dans la liste des problèmes du scan. */
export function batteryProblems(b: BatteryDetailed): string[] {
  const p: string[] = [];
  if (b.battery_health_percent != null && b.battery_health_percent < 80)
    p.push(`🔋 Batterie "${b.name}": santé faible (${fr(b.battery_health_percent)}%)`);
  if (b.cycle_count != null && b.cycle_count > 400)
    p.push(`🔋 Batterie "${b.name}": ${b.cycle_count} cycles — remplacement recommandé`);
  return p;
}
