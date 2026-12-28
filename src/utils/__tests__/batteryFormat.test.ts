import { describe, it, expect } from "vitest";
import { batteryRows, batteryProblems, healthLabel, healthLevel } from "../batteryFormat";
import type { BatteryDetailed } from "@/types/diagnostic";

const bat = (over: Partial<BatteryDetailed> = {}): BatteryDetailed => ({
  name: "DELL 0FDRT47", status: "Sur batterie (décharge)", estimated_charge_remaining: 50, estimated_run_time: "1 h 30 min",
  design_capacity: 56000, full_charge_capacity: 42000, battery_health_percent: 75, chemistry: "Lithium-polymère", cycle_count: 412,
  manufacturer: "LGC", serial_number: "1234", manufacture_date: "2021-03-14", wear_percent: 25, wear_mwh: 14000,
  remaining_capacity_mwh: 21000, voltage_mv: 11400, charge_rate_mw: null, discharge_rate_mw: 14000, power_online: false, charging: false,
  time_to_empty_min: 90, time_to_full_min: null, full_runtime_min: 180,
  verdict_level: "warn", verdict: "Batterie usée : 75 % de la capacité d'origine", advice: "Remplacement à prévoir.", capacity_source: "powercfg",
  ...over,
});

describe("batteryFormat", () => {
  it("donne la fiche complète avec les valeurs mesurées", () => {
    const rows = Object.fromEntries(batteryRows(bat()));
    expect(rows["Santé"]).toBe("75,0 %");
    expect(rows["Usure"]).toContain("25,0 %");
    expect(rows["Tension"]).toBe("11,40 V");
    expect(rows["Consommation"]).toBe("14,0 W");
    expect(rows["Cycles de charge"]).toBe("412");
    expect(rows["Autonomie d'une charge complète"]).toContain("3 h 00 min");
    expect(rows["Numéro de série"]).toBe("1234");
  });

  it("n'écrit ni 0 ni 100 % pour une valeur absente", () => {
    const b = bat({ battery_health_percent: null, wear_percent: null, wear_mwh: null, design_capacity: 0, cycle_count: null, voltage_mv: null, discharge_rate_mw: null, full_runtime_min: null });
    const rows = Object.fromEntries(batteryRows(b));
    expect(rows["Santé"]).toBe("non mesurable");
    expect(rows["Usure"]).toBe("non mesurable");
    expect(rows["Capacité de conception"]).toBe("non communiqué");
    expect(rows["Cycles de charge"]).toBe("non communiqué");
    expect(rows["Tension"]).toBe("non communiqué");
    expect(healthLabel(b)).toBe("non mesurable");
    expect(healthLevel(b)).toBe("neutral");
    expect(batteryProblems(b)).toEqual([]);
  });

  it("signale santé faible et cycles élevés", () => {
    expect(batteryProblems(bat())).toHaveLength(2);
    expect(batteryProblems(bat({ battery_health_percent: 92, cycle_count: 120 }))).toEqual([]);
    expect(healthLevel(bat({ battery_health_percent: 55 }))).toBe("danger");
    expect(healthLevel(bat({ battery_health_percent: 85 }))).toBe("success");
  });
});
