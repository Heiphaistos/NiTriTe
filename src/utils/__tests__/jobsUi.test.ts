import { describe, it, expect, beforeEach, vi } from "vitest";
import { mount } from "@vue/test-utils";
import { createPinia, setActivePinia } from "pinia";

const invokeRaw = vi.fn(async () => true);
vi.mock("@/utils/invoke", () => ({
  invokeRaw: (...a: unknown[]) => invokeRaw(...(a as [])),
  invoke: vi.fn(),
  isTauriContext: () => false,
}));

import JobCard from "@/components/shared/JobCard.vue";
import { useJobsStore } from "@/stores/jobs";
import type { Job } from "@/utils/jobFormat";

const job = (over: Partial<Job> = {}): Job => ({
  id: "job-1", kind: "recovery", title: "Récupération vers E:\\Recup", status: "running", message: "photo.jpg",
  percent: 42.5, bytes_done: 425, bytes_total: 1000, items_done: 3, items_total: 10,
  speed_bps: 50 * 1024 * 1024, eta_secs: 75, elapsed_secs: 30, started_at_ms: 0,
  can_pause: true, can_cancel: true, warnings: 0, result: "", ...over,
});

describe("suivi des opérations", () => {
  beforeEach(() => { setActivePinia(createPinia()); invokeRaw.mockClear(); });

  it("affiche pourcentage, débit et temps restant mesurés", () => {
    const w = mount(JobCard, { props: { job: job() } });
    const t = w.text();
    expect(t).toContain("42,5 %");
    expect(t).toContain("50,0 Mo/s");
    expect(t).toContain("1 min 15 s");
    expect(t).toContain("Pause");
    expect(t).toContain("Arrêter");
  });

  it("sans total connu : aucun pourcentage, barre indéterminée", () => {
    const w = mount(JobCard, { props: { job: job({ percent: null, bytes_total: 0, bytes_done: 0, items_total: 0, speed_bps: null, eta_secs: null }) } });
    expect(w.find(".job-pct").text()).toBe("—");
    expect(w.find(".job-bar").classes()).toContain("indeterminate");
    expect(w.text()).toContain("Temps restant : —");
  });

  it("en pause : propose Reprendre ; pause indisponible : le dit", () => {
    expect(mount(JobCard, { props: { job: job({ status: "paused" }) } }).text()).toContain("Reprendre");
    const noPause = mount(JobCard, { props: { job: job({ can_pause: false }) } }).text();
    expect(noPause).not.toContain("Reprendre");
    expect(noPause).toContain("Pause non disponible");
  });

  it("l'arrêt demande une confirmation avant d'agir", async () => {
    const w = mount(JobCard, { props: { job: job() } });
    const stop = w.findAll("button").find(b => b.text().includes("Arrêter"))!;
    await stop.trigger("click");
    expect(invokeRaw).not.toHaveBeenCalled();
    expect(w.text()).toContain("Arrêter cette opération ?");
    await w.findAll("button").find(b => b.text().includes("Oui, arrêter"))!.trigger("click");
    expect(invokeRaw).toHaveBeenCalledWith("job_cancel", { id: "job-1" });
  });

  it("terminé : plus de boutons, le bilan est affiché", () => {
    const w = mount(JobCard, { props: { job: job({ status: "done", percent: 100, can_pause: false, can_cancel: false, result: "12 fichier(s) copié(s)" }), dismissible: true } });
    expect(w.text()).toContain("12 fichier(s) copié(s)");
    expect(w.text()).not.toContain("Pause");
    expect(w.text()).not.toContain("Arrêter");
  });

  it("le magasin suit l'opération et ouvre la fenêtre à son démarrage", () => {
    const s = useJobsStore();
    expect(s.panelOpen).toBe(false);
    s.upsert(job());
    expect(s.panelOpen).toBe(true);
    expect(s.hasActive).toBe(true);
    s.panelOpen = false;
    s.upsert(job({ percent: 80 }));
    expect(s.panelOpen).toBe(false);
    expect(s.jobs).toHaveLength(1);
    s.upsert(job({ status: "done", percent: 100 }));
    expect(s.hasActive).toBe(false);
    s.upsert(job({ id: "job-2", kind: "clone" }));
    expect(s.latestOfKind("clone")?.id).toBe("job-2");
    expect(s.latestOfKind("recovery")?.status).toBe("done");
    expect(s.latestOfKind("image")).toBeNull();
  });
});
