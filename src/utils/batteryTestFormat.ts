/** Test de décharge de la batterie : types, courbe et rapports (sans Vue). */
import { escapeHtml, htmlPage } from "@/utils/saveReport";

export interface BatterySample { t_secs: number; percent: number | null; remaining_mwh: number | null; rate_mw: number | null; voltage_mv: number | null; on_ac: boolean }
export interface BatteryTestResult {
  duration_secs: number; start_percent: number | null; end_percent: number | null; energy_used_mwh: number | null;
  average_power_mw: number | null; percent_per_hour: number | null; measured_full_capacity_mwh: number | null;
  declared_full_capacity_mwh: number | null; design_capacity_mwh: number | null; measured_health_percent: number | null;
  projected_runtime_min: number | null; min_voltage_mv: number | null; max_voltage_mv: number | null;
  verdict_level: "ok" | "warn" | "bad" | "unknown"; verdict: string; notes: string[]; stop_reason: string;
}
export interface BatteryTestState {
  running: boolean; battery_name: string; stop_at_percent: number; interval_secs: number;
  samples: BatterySample[]; result: BatteryTestResult | null; error: string;
}

const NA = "non mesuré";

export function duration(secs: number): string {
  const m = Math.round(secs / 60);
  return m >= 60 ? `${Math.floor(m / 60)} h ${String(m % 60).padStart(2, "0")}` : `${m} min`;
}

export function resultRows(r: BatteryTestResult): [string, string][] {
  const mwh = (v: number | null) => (v === null ? NA : `${v.toLocaleString("fr-FR")} mWh`);
  return [
    ["Durée du test", duration(r.duration_secs)],
    ["Charge au début / à la fin", r.start_percent === null || r.end_percent === null ? NA : `${r.start_percent} % → ${r.end_percent} %`],
    ["Énergie réellement fournie", mwh(r.energy_used_mwh)],
    ["Puissance moyenne consommée", r.average_power_mw === null ? NA : `${(r.average_power_mw / 1000).toFixed(1).replace(".", ",")} W`],
    ["Vitesse de décharge", r.percent_per_hour === null ? NA : `${r.percent_per_hour.toFixed(1).replace(".", ",")} % par heure`],
    ["Autonomie mesurée (100 % → 0 %)", r.projected_runtime_min === null ? NA : duration(r.projected_runtime_min * 60)],
    ["Capacité pleine mesurée", mwh(r.measured_full_capacity_mwh)],
    ["Capacité pleine annoncée par la batterie", mwh(r.declared_full_capacity_mwh)],
    ["Capacité d'origine", mwh(r.design_capacity_mwh)],
    ["Santé mesurée", r.measured_health_percent === null ? NA : `${r.measured_health_percent} %`],
    ["Tension minimale / maximale", r.min_voltage_mv === null || r.max_voltage_mv === null ? NA : `${(r.min_voltage_mv / 1000).toFixed(2)} V / ${(r.max_voltage_mv / 1000).toFixed(2)} V`],
    ["Fin du test", r.stop_reason],
  ];
}

export interface Curve { points: string; width: number; height: number; xTicks: { x: number; label: string }[]; yTicks: { y: number; label: string }[] }

/** Courbe charge (%) / temps pour un SVG : origine en haut à gauche, marges comprises. */
export function curve(samples: BatterySample[], width = 560, height = 180): Curve | null {
  const pts = samples.filter((s) => s.percent !== null && !s.on_ac);
  if (pts.length < 2) return null;
  const pad = { l: 36, r: 8, t: 8, b: 22 };
  const tMax = Math.max(pts[pts.length - 1].t_secs, 1);
  const x = (t: number) => pad.l + (t / tMax) * (width - pad.l - pad.r);
  const y = (p: number) => pad.t + (1 - p / 100) * (height - pad.t - pad.b);
  const points = pts.map((s) => `${x(s.t_secs).toFixed(1)},${y(s.percent as number).toFixed(1)}`).join(" ");
  const xTicks = [0, 0.25, 0.5, 0.75, 1].map((f) => ({ x: x(tMax * f), label: duration(tMax * f) }));
  const yTicks = [0, 25, 50, 75, 100].map((p) => ({ y: y(p), label: `${p} %` }));
  return { points, width, height, xTicks, yTicks };
}

export function curveSvg(samples: BatterySample[]): string {
  const c = curve(samples);
  if (!c) return "";
  const grid = c.yTicks.map((t) => `<line x1="36" x2="${c.width - 8}" y1="${t.y}" y2="${t.y}" stroke="#ddd"/><text x="32" y="${t.y + 4}" font-size="10" text-anchor="end" fill="#666">${t.label}</text>`).join("");
  const xs = c.xTicks.map((t) => `<text x="${t.x}" y="${c.height - 6}" font-size="10" text-anchor="middle" fill="#666">${t.label}</text>`).join("");
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${c.width} ${c.height}" width="${c.width}" height="${c.height}" role="img" aria-label="Courbe de décharge">${grid}${xs}<polyline fill="none" stroke="#e8590c" stroke-width="2" points="${c.points}"/></svg>`;
}

export function testText(st: BatteryTestState): string {
  const r = st.result;
  const lines = ["TEST DE DÉCHARGE DE LA BATTERIE", "===============================", st.battery_name ? `Batterie : ${st.battery_name}` : ""].filter(Boolean);
  if (!r) return [...lines, "Test non terminé."].join("\n");
  lines.push("", `Verdict : ${r.verdict}`, ...r.notes.map((n) => `  · ${n}`), "");
  for (const [k, v] of resultRows(r)) lines.push(`${k.padEnd(42)} : ${v}`);
  lines.push("", "Relevés (temps ; charge ; énergie restante ; puissance ; tension)");
  for (const s of st.samples) {
    lines.push(`  ${duration(s.t_secs).padStart(8)} ; ${s.percent ?? "—"} % ; ${s.remaining_mwh ?? "—"} mWh ; ${s.rate_mw ?? "—"} mW ; ${s.voltage_mv ?? "—"} mV${s.on_ac ? " ; sur secteur" : ""}`);
  }
  return lines.join("\n");
}

export function testHtml(st: BatteryTestState, date: string): string {
  const e = escapeHtml;
  const r = st.result;
  let body = `<h1>Test de décharge de la batterie</h1><div class="sub">${e(st.battery_name || "Batterie")} — ${e(date)}</div>`;
  if (!r) return htmlPage("Test de batterie", `${body}<p>Test non terminé.</p>`);
  body += `<p class="${r.verdict_level}">${e(r.verdict)}</p>`;
  if (r.notes.length) body += `<ul>${r.notes.map((n) => `<li>${e(n)}</li>`).join("")}</ul>`;
  body += `<h2>Mesures</h2><table>${resultRows(r).map(([k, v]) => `<tr><th>${e(k)}</th><td>${e(v)}</td></tr>`).join("")}</table>`;
  body += `<h2>Courbe de décharge</h2>${curveSvg(st.samples)}`;
  body += `<h2>Relevés</h2><table><tr><th>Temps</th><th>Charge</th><th>Énergie restante</th><th>Puissance</th><th>Tension</th></tr>${st.samples
    .map((s) => `<tr><td>${duration(s.t_secs)}</td><td>${s.percent ?? "—"} %</td><td>${s.remaining_mwh ?? "—"} mWh</td><td>${s.rate_mw ?? "—"} mW</td><td>${s.voltage_mv ?? "—"} mV</td></tr>`)
    .join("")}</table>`;
  return htmlPage("Test de batterie", body);
}
