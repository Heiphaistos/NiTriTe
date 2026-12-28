<script setup lang="ts">
import { computed, ref } from "vue";
import { Pause, Play, Square, X, AlertTriangle, CheckCircle, XCircle, Ban } from "lucide-vue-next";
import NButton from "@/components/ui/NButton.vue";
import { useJobsStore } from "@/stores/jobs";
import {
  type Job, isFinished, formatDuration, formatPercent, formatProgressAmount, formatSpeed, statusLabel,
} from "@/utils/jobFormat";

const props = defineProps<{ job: Job; dismissible?: boolean }>();
const store = useJobsStore();

const busy = ref(false);
const confirmStop = ref(false);
const done = computed(() => isFinished(props.job.status));
const amount = computed(() => formatProgressAmount(props.job));
const barWidth = computed(() => (props.job.percent == null ? "100%" : `${Math.min(100, Math.max(0, props.job.percent))}%`));

async function run(action: (id: string) => Promise<unknown>) {
  if (busy.value) return;
  busy.value = true;
  try { await action(props.job.id); } catch { /* l'état réel revient par l'événement */ }
  busy.value = false;
}
function stop() {
  confirmStop.value = false;
  void run(store.cancel);
}
</script>

<template>
  <div class="job-card" :class="`is-${job.status}`">
    <div class="job-head">
      <span class="job-state">
        <CheckCircle v-if="job.status === 'done'" :size="14" />
        <XCircle v-else-if="job.status === 'error'" :size="14" />
        <Ban v-else-if="job.status === 'cancelled'" :size="14" />
        <Pause v-else-if="job.status === 'paused'" :size="14" />
        <span v-else class="job-pulse" />
        {{ statusLabel(job.status) }}
      </span>
      <span class="job-title" :title="job.title">{{ job.title }}</span>
      <button v-if="done && dismissible" class="job-x" title="Retirer de la liste" @click="store.dismiss(job.id)">
        <X :size="14" />
      </button>
    </div>

    <div class="job-bar" :class="{ indeterminate: job.percent == null && !done }">
      <div class="job-bar-fill" :style="{ width: barWidth }" />
    </div>

    <div class="job-figures">
      <span class="job-pct">{{ formatPercent(job.percent) }}</span>
      <span v-if="amount">{{ amount }}</span>
      <span v-if="!done" title="Débit moyen des dernières secondes">Débit : {{ formatSpeed(job.speed_bps) }}</span>
      <span v-if="!done" title="Calculé à partir du débit mesuré">Temps restant : {{ formatDuration(job.eta_secs) }}</span>
      <span title="Pauses non comptées">Durée : {{ formatDuration(job.elapsed_secs) }}</span>
      <span v-if="job.warnings > 0" class="job-warn"><AlertTriangle :size="12" /> {{ job.warnings }} élément(s) en erreur</span>
    </div>

    <p v-if="!done && job.message" class="job-msg" :title="job.message">{{ job.message }}</p>
    <p v-if="done && job.result" class="job-result">{{ job.result }}</p>

    <div v-if="!done" class="job-actions">
      <template v-if="confirmStop">
        <span class="job-confirm">Arrêter cette opération ?</span>
        <NButton size="sm" variant="danger" :loading="busy" @click="stop">Oui, arrêter</NButton>
        <NButton size="sm" variant="ghost" @click="confirmStop = false">Continuer</NButton>
      </template>
      <template v-else>
        <NButton v-if="job.can_pause && job.status === 'running'" size="sm" variant="secondary" :loading="busy" @click="run(store.pause)">
          <Pause :size="13" /> Pause
        </NButton>
        <NButton v-if="job.can_pause && job.status === 'paused'" size="sm" variant="primary" :loading="busy" @click="run(store.resume)">
          <Play :size="13" /> Reprendre
        </NButton>
        <NButton v-if="job.can_cancel && job.status !== 'cancelling'" size="sm" variant="ghost" @click="confirmStop = true">
          <Square :size="13" /> Arrêter
        </NButton>
        <span v-if="!job.can_pause && job.status === 'running'" class="job-note">Pause non disponible pour cette opération</span>
      </template>
    </div>
  </div>
</template>

<style scoped>
.job-card {
  display: flex; flex-direction: column; gap: 8px;
  padding: 12px 14px; border-radius: var(--radius-lg);
  border: 1px solid var(--border); background: var(--bg-secondary);
  min-width: 0;
}
.job-card.is-done { border-color: color-mix(in srgb, var(--success) 45%, var(--border)); }
.job-card.is-error { border-color: color-mix(in srgb, var(--danger) 55%, var(--border)); }
.job-card.is-paused, .job-card.is-cancelled { border-color: color-mix(in srgb, var(--warning) 50%, var(--border)); }

.job-head { display: flex; align-items: center; gap: 10px; min-width: 0; }
.job-state {
  display: inline-flex; align-items: center; gap: 5px; flex-shrink: 0;
  font-size: 11px; font-weight: 700; text-transform: uppercase; letter-spacing: .04em;
  padding: 2px 8px; border-radius: 99px;
  background: var(--bg-tertiary); color: var(--text-secondary);
}
.is-running .job-state, .is-cancelling .job-state { color: var(--accent-primary); }
.is-done .job-state { color: var(--success); }
.is-error .job-state { color: var(--danger); }
.is-paused .job-state, .is-cancelled .job-state { color: var(--warning); }
.job-pulse { width: 7px; height: 7px; border-radius: 50%; background: currentColor; animation: job-pulse 1.2s ease-in-out infinite; }
@keyframes job-pulse { 0%, 100% { opacity: 1; } 50% { opacity: .25; } }

.job-title { flex: 1; min-width: 0; font-size: 13px; font-weight: 600; color: var(--text-primary); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.job-x { flex-shrink: 0; display: grid; place-items: center; width: 24px; height: 24px; border: none; border-radius: var(--radius-sm); background: transparent; color: var(--text-muted); cursor: pointer; }
.job-x:hover { background: var(--bg-tertiary); color: var(--text-primary); }

.job-bar { height: 8px; border-radius: 99px; background: var(--bg-tertiary); overflow: hidden; }
.job-bar-fill { height: 100%; border-radius: 99px; background: var(--accent-primary); transition: width .25s linear; }
.is-done .job-bar-fill { background: var(--success); }
.is-error .job-bar-fill { background: var(--danger); }
.is-paused .job-bar-fill, .is-cancelled .job-bar-fill { background: var(--warning); }
/* Total inconnu : barre pleine largeur hachurée, jamais une longueur qui
   ressemblerait à un avancement. Les hachures défilent si les animations
   sont actives ; immobiles, elles restent lisibles comme « en cours ». */
.job-bar.indeterminate .job-bar-fill {
  width: 100% !important; opacity: .55;
  background: repeating-linear-gradient(135deg, var(--accent-primary) 0 8px, transparent 8px 16px);
  background-size: 22.63px 100%;
  animation: job-stripes 1s linear infinite;
}
.is-paused .job-bar.indeterminate .job-bar-fill { animation-play-state: paused; }
@keyframes job-stripes { from { background-position-x: 0; } to { background-position-x: 22.63px; } }

.job-figures { display: flex; flex-wrap: wrap; gap: 4px 16px; font-size: 12px; color: var(--text-secondary); font-variant-numeric: tabular-nums; }
.job-pct { font-weight: 700; color: var(--text-primary); }
.job-warn { display: inline-flex; align-items: center; gap: 4px; color: var(--warning); }

.job-msg { margin: 0; font-size: 12px; color: var(--text-muted); font-family: "JetBrains Mono", monospace; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.job-result { margin: 0; font-size: 12px; line-height: 1.5; color: var(--text-secondary); overflow-wrap: anywhere; }

.job-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
.job-confirm { font-size: 12px; font-weight: 600; color: var(--text-primary); }
.job-note { font-size: 11px; color: var(--text-muted); }

@media (prefers-reduced-motion: reduce) {
  .job-pulse, .job-bar.indeterminate .job-bar-fill { animation: none; }
  .job-bar-fill { transition: none; }
}
</style>
