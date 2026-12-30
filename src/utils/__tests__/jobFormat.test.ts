import { describe, it, expect } from "vitest";
import { formatBytes, formatSpeed, formatDuration, formatPercent, formatProgressAmount, statusLabel, isFinished } from "../jobFormat";

describe("jobFormat", () => {
  it("formate les tailles en unités binaires françaises", () => {
    expect(formatBytes(0)).toBe("0 o");
    expect(formatBytes(1023)).toBe("1023 o");
    expect(formatBytes(1024)).toBe("1,00 Ko");
    expect(formatBytes(1536 * 1024)).toBe("1,50 Mo");
    expect(formatBytes(250 * 1024 ** 3)).toBe("250 Go");
    expect(formatBytes(2 * 1024 ** 4)).toBe("2,00 To");
  });

  it("n'invente pas de valeur quand la mesure manque", () => {
    expect(formatBytes(null)).toBe("—");
    expect(formatBytes(-1)).toBe("—");
    expect(formatBytes(NaN)).toBe("—");
    expect(formatSpeed(null)).toBe("—");
    expect(formatSpeed(0)).toBe("—");
    expect(formatDuration(null)).toBe("—");
    expect(formatDuration(-3)).toBe("—");
    expect(formatPercent(null)).toBe("—");
  });

  it("formate les durées", () => {
    expect(formatDuration(0)).toBe("0 s");
    expect(formatDuration(59)).toBe("59 s");
    expect(formatDuration(75)).toBe("1 min 15 s");
    expect(formatDuration(3700)).toBe("1 h 01 min");
    expect(formatDuration(90000)).toBe("1 j 1 h");
  });

  it("formate débit et pourcentage", () => {
    expect(formatSpeed(120 * 1024 * 1024)).toBe("120 Mo/s");
    expect(formatPercent(42.46)).toBe("42,5 %");
    expect(formatPercent(100)).toBe("100 %");
    expect(formatPercent(250)).toBe("100 %");
  });

  it("décrit l'avancement selon ce qui est connu", () => {
    expect(formatProgressAmount({ bytes_done: 1024 ** 3, bytes_total: 4 * 1024 ** 3, items_done: 0, items_total: 0 })).toBe("1,00 Go sur 4,00 Go");
    expect(formatProgressAmount({ bytes_done: 9e12, bytes_total: 1024 ** 3, items_done: 0, items_total: 0 })).toBe("1,00 Go sur 1,00 Go");
    expect(formatProgressAmount({ bytes_done: 2048, bytes_total: 0, items_done: 0, items_total: 0 })).toBe("2,00 Ko");
    expect(formatProgressAmount({ bytes_done: 0, bytes_total: 0, items_done: 3, items_total: 10 })).toBe("3 sur 10");
    expect(formatProgressAmount({ bytes_done: 0, bytes_total: 0, items_done: 0, items_total: 0 })).toBe("");
  });

  it("libellés et états finaux", () => {
    expect(statusLabel("paused")).toBe("En pause");
    expect(isFinished("done") && isFinished("error") && isFinished("cancelled")).toBe(true);
    expect(isFinished("running") || isFinished("paused") || isFinished("cancelling")).toBe(false);
  });
});
