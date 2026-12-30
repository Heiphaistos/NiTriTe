<script setup lang="ts">
import { computed } from "vue";
import { Activity, Minus } from "lucide-vue-next";
import NButton from "@/components/ui/NButton.vue";
import JobCard from "@/components/shared/JobCard.vue";
import { useJobsStore } from "@/stores/jobs";
import { formatPercent } from "@/utils/jobFormat";

/**
 * Fenêtre de suivi des opérations longues, visible depuis toutes les pages.
 * Réduite, elle laisse une pastille avec l'avancement ; l'opération continue.
 */
const store = useJobsStore();

const lead = computed(() => store.active[0] ?? null);
const chipLabel = computed(() => {
  if (!lead.value) return `${store.finished.length} terminée(s)`;
  const more = store.active.length > 1 ? ` (+${store.active.length - 1})` : "";
  const pct = lead.value.percent == null ? "" : ` ${formatPercent(lead.value.percent)}`;
  return `${lead.value.status === "paused" ? "En pause" : "En cours"}${pct}${more}`;
});
</script>

<template>
  <Teleport to="body">
    <!-- Pastille : toujours accessible tant qu'il reste une opération à consulter -->
    <button
      v-if="store.jobs.length > 0 && !store.panelOpen"
      class="jobs-chip"
      :class="{ active: store.hasActive, paused: lead?.status === 'paused' }"
      title="Ouvrir le suivi des opérations"
      @click="store.panelOpen = true"
    >
      <Activity :size="15" />
      <span>{{ chipLabel }}</span>
    </button>

    <Transition name="jobs-pop">
      <section v-if="store.panelOpen" class="jobs-panel" role="dialog" aria-label="Suivi des opérations">
        <header class="jobs-head">
          <Activity :size="16" />
          <h3>Opérations</h3>
          <span class="jobs-count">{{ store.active.length }} en cours</span>
          <button class="jobs-min" title="Réduire (l'opération continue)" @click="store.panelOpen = false">
            <Minus :size="16" />
          </button>
        </header>

        <div class="jobs-body">
          <p v-if="store.jobs.length === 0" class="jobs-empty">Aucune opération en cours.</p>
          <JobCard v-for="j in store.active" :key="j.id" :job="j" />
          <template v-if="store.finished.length">
            <div class="jobs-sep">
              <span>Terminées</span>
              <NButton size="sm" variant="ghost" @click="store.dismissFinished()">Tout retirer</NButton>
            </div>
            <JobCard v-for="j in [...store.finished].reverse()" :key="j.id" :job="j" dismissible />
          </template>
        </div>

        <footer v-if="store.hasActive" class="jobs-foot">
          Vous pouvez réduire cette fenêtre et continuer à utiliser NiTriTe. Ne fermez pas l'application et ne débranchez aucun disque tant qu'une opération est en cours.
        </footer>
      </section>
    </Transition>
  </Teleport>
</template>

<style scoped>
.jobs-chip {
  position: fixed; right: 16px; bottom: 44px; z-index: 8900;
  display: inline-flex; align-items: center; gap: 8px;
  padding: 8px 14px; border-radius: 99px;
  border: 1px solid var(--border-hover, var(--border)); background: var(--bg-secondary);
  color: var(--text-secondary); font: inherit; font-size: 12px; font-weight: 600;
  font-variant-numeric: tabular-nums;
  box-shadow: var(--shadow-lg, 0 8px 24px rgba(0,0,0,.35)); cursor: pointer;
}
.jobs-chip:hover { color: var(--text-primary); }
.jobs-chip.active { color: var(--accent-primary); border-color: var(--accent-primary); }
.jobs-chip.paused { color: var(--warning); border-color: var(--warning); }

.jobs-panel {
  position: fixed; right: 16px; bottom: 44px; z-index: 8900;
  width: min(460px, calc(100vw - 32px)); max-height: min(72vh, 640px);
  display: flex; flex-direction: column;
  border: 1px solid var(--border-hover, var(--border)); border-radius: var(--radius-xl, 14px);
  background: var(--bg-primary); box-shadow: var(--shadow-xl, 0 16px 48px rgba(0,0,0,.5));
  overflow: hidden;
}
.jobs-head {
  display: flex; align-items: center; gap: 8px; padding: 12px 14px;
  border-bottom: 1px solid var(--border); color: var(--accent-primary);
}
.jobs-head h3 { margin: 0; font-size: 14px; font-weight: 700; color: var(--text-primary); }
.jobs-count { margin-left: auto; font-size: 11px; color: var(--text-muted); font-variant-numeric: tabular-nums; }
.jobs-min { display: grid; place-items: center; width: 28px; height: 28px; border: none; border-radius: var(--radius-sm); background: transparent; color: var(--text-muted); cursor: pointer; }
.jobs-min:hover { background: var(--bg-tertiary); color: var(--text-primary); }

.jobs-body { display: flex; flex-direction: column; gap: 10px; padding: 12px; overflow-y: auto; min-height: 0; }
.jobs-empty { margin: 8px 0; text-align: center; font-size: 12px; color: var(--text-muted); }
.jobs-sep { display: flex; align-items: center; justify-content: space-between; font-size: 11px; font-weight: 700; text-transform: uppercase; letter-spacing: .05em; color: var(--text-muted); }
.jobs-foot { padding: 10px 14px; border-top: 1px solid var(--border); font-size: 11px; line-height: 1.5; color: var(--text-muted); }

.jobs-pop-enter-active, .jobs-pop-leave-active { transition: opacity .16s ease, transform .16s ease; }
.jobs-pop-enter-from, .jobs-pop-leave-to { opacity: 0; transform: translateY(8px); }
@media (prefers-reduced-motion: reduce) {
  .jobs-pop-enter-active, .jobs-pop-leave-active { transition: none; }
}
</style>
