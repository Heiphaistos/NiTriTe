import { defineStore } from "pinia";
import { computed, ref } from "vue";
import { invokeRaw, isTauriContext } from "@/utils/invoke";
import { isFinished, type Job } from "@/utils/jobFormat";

/**
 * Opérations longues (récupération, clonage, image disque, test de surface,
 * sauvegarde) : état publié par le backend sur l'événement `job-update`.
 * Une seule source pour toutes les pages et pour la fenêtre de suivi.
 */
export const useJobsStore = defineStore("jobs", () => {
  const jobs = ref<Job[]>([]);
  /** Fenêtre de suivi ouverte. */
  const panelOpen = ref(false);
  let started = false;

  const active = computed(() => jobs.value.filter(j => !isFinished(j.status)));
  const finished = computed(() => jobs.value.filter(j => isFinished(j.status)));
  const hasActive = computed(() => active.value.length > 0);

  function upsert(job: Job) {
    const i = jobs.value.findIndex(j => j.id === job.id);
    if (i === -1) {
      jobs.value.push(job);
      // Une nouvelle opération ouvre la fenêtre de suivi.
      if (!isFinished(job.status)) panelOpen.value = true;
    } else {
      jobs.value[i] = job;
    }
  }

  /** À appeler une fois au démarrage de l'application. */
  async function start() {
    if (started || !isTauriContext()) return;
    started = true;
    try {
      const { listen } = await import("@tauri-apps/api/event");
      await listen<Job>("job-update", ev => upsert(ev.payload));
      // Opérations déjà en cours (rechargement de l'interface).
      const current = await invokeRaw<Job[]>("jobs_list");
      current.forEach(upsert);
    } catch {
      started = false;
    }
  }

  /** Opération en cours la plus récente d'une famille, sinon la dernière terminée. */
  function latestOfKind(kind: string): Job | null {
    const mine = jobs.value.filter(j => j.kind === kind);
    return [...mine].reverse().find(j => !isFinished(j.status)) ?? mine[mine.length - 1] ?? null;
  }

  const pause = (id: string) => invokeRaw<boolean>("job_pause", { id });
  const resume = (id: string) => invokeRaw<boolean>("job_resume", { id });
  const cancel = (id: string) => invokeRaw<boolean>("job_cancel", { id });

  async function dismiss(id: string) {
    try { await invokeRaw<boolean>("job_dismiss", { id }); } catch { /* déjà retirée */ }
    jobs.value = jobs.value.filter(j => j.id !== id);
  }

  async function dismissFinished() {
    await Promise.all(finished.value.map(j => dismiss(j.id)));
  }

  return { jobs, panelOpen, active, finished, hasActive, start, upsert, latestOfKind, pause, resume, cancel, dismiss, dismissFinished };
});
