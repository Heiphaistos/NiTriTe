import { describe, it, expect } from "vitest";
import { curve, curveSvg, duration, resultRows, testHtml, testText, type BatterySample, type BatteryTestResult, type BatteryTestState } from "@/utils/batteryTestFormat";

const s = (min: number, percent: number | null, on_ac = false): BatterySample => ({ t_secs: min * 60, percent, remaining_mwh: 30000, rate_mw: 12000, voltage_mv: 11400, on_ac });
const result: BatteryTestResult = {
  duration_secs: 3600, start_percent: 90, end_percent: 60, energy_used_mwh: 13500, average_power_mw: 13500, percent_per_hour: 30,
  measured_full_capacity_mwh: 45000, declared_full_capacity_mwh: 45000, design_capacity_mwh: 50000, measured_health_percent: 90,
  projected_runtime_min: 200, min_voltage_mv: 11000, max_voltage_mv: 12400, verdict_level: "ok", verdict: "Batterie en bon état", notes: ["note <1>"], stop_reason: "Niveau d'arrêt atteint.",
};
const state: BatteryTestState = { running: false, battery_name: "DELL <X>", stop_at_percent: 20, interval_secs: 30, samples: [s(0, 90), s(30, 75), s(60, 60)], result, error: "" };

describe("batteryTestFormat", () => {
  it("durées lisibles", () => {
    expect(duration(45 * 60)).toBe("45 min");
    expect(duration(200 * 60)).toBe("3 h 20");
  });

  it("une mesure absente est dite non mesurée", () => {
    const rows = resultRows({ ...result, energy_used_mwh: null, measured_health_percent: null });
    expect(rows.find((r) => r[0] === "Énergie réellement fournie")?.[1]).toBe("non mesuré");
    expect(rows.find((r) => r[0] === "Santé mesurée")?.[1]).toBe("non mesuré");
    expect(rows.find((r) => r[0].startsWith("Autonomie"))?.[1]).toBe("3 h 20");
  });

  it("la courbe ignore les relevés sur secteur et demande deux points", () => {
    expect(curve([s(0, 90)])).toBeNull();
    expect(curve([s(0, 90), s(10, null), s(20, 80, true)])).toBeNull();
    const c = curve([s(0, 100), s(60, 0)], 560, 180)!;
    expect(c.points).toBe("36.0,8.0 552.0,158.0");
    expect(curveSvg(state.samples)).toContain("<polyline");
  });

  it("rapports : contenu complet et textes échappés", () => {
    const html = testHtml(state, "29/12/2026");
    expect(html).toContain("DELL &lt;X&gt;");
    expect(html).toContain("note &lt;1&gt;");
    expect(html).toContain("<svg");
    const txt = testText(state);
    expect(txt).toContain("Verdict : Batterie en bon état");
    expect(txt).toContain("45 000 mWh".replace(" ", "\u202f"));
    expect(testText({ ...state, result: null })).toContain("Test non terminé");
  });
});
