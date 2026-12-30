<script setup lang="ts">
/** Test de décharge : mesure ce que la batterie fournit réellement. */
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { invoke, isTauriContext } from "@/utils/invoke";
import NButton from "@/components/ui/NButton.vue";
import NBadge from "@/components/ui/NBadge.vue";
import JobInline from "@/components/shared/JobInline.vue";
import { useNotificationStore } from "@/stores/notifications";
import { Activity, AlertTriangle, Download } from "lucide-vue-next";
import { saveTextFile } from "@/utils/saveReport";
import { curve, resultRows, testHtml, testText, type BatteryTestState } from "@/utils/batteryTestFormat";

const notify = useNotificationStore();
const state = ref<BatteryTestState | null>(null);
const stopAt = ref(20);
const starting = ref(false);
let timer: ReturnType<typeof setInterval> | null = null;

const running = computed(() => state.value?.running === true);
const chart = computed(() => (state.value ? curve(state.value.samples) : null));
const last = computed(() => state.value?.samples[state.value.samples.length - 1] ?? null);

async function refresh() {
  if (!isTauriContext()) return;
  try {
    state.value = await invoke<BatteryTestState | null>("battery_test_state");
  } catch { /* état indisponible : on garde le dernier connu */ }
  if (!running.value && timer) { clearInterval(timer); timer = null; }
}

function watch() {
  if (!timer) timer = setInterval(refresh, 5000);
}

async function start() {
  starting.value = true;
  try {
    await invoke("battery_test_start", { stopAtPercent: stopAt.value, intervalSecs: 30 });
    // Le démarrage réel (chargeur débranché ? batterie présente ?) est vérifié
    // côté système : on relit l'état pour afficher son éventuel refus.
    await new Promise((r) => setTimeout(r, 1500));
    await refresh();
    if (running.value) watch();
  } catch (e: unknown) {
    notify.error("Test de batterie", e instanceof Error ? e.message : String(e));
  } finally {
    starting.value = false;
  }
}

async function exportAs(format: "txt" | "html" | "json") {
  if (!state.value) return;
  try {
    const content = format === "txt" ? testText(state.value)
      : format === "json" ? JSON.stringify(state.value, null, 2)
      : testHtml(state.value, new Date().toLocaleString("fr-FR"));
    const path = await saveTextFile(`test-batterie-${new Date().toISOString().slice(0, 10)}.${format}`, content, format);
    if (path) notify.success("Rapport enregistré", path);
  } catch (e: unknown) {
    notify.error("Export impossible", e instanceof Error ? e.message : String(e));
  }
}

onMounted(async () => { await refresh(); if (running.value) watch(); });
onBeforeUnmount(() => { if (timer) clearInterval(timer); });
</script>

<template>
  <div class="bt card-block">
    <div class="bt-head">
      <div class="block-title"><Activity :size="14" /> Test de décharge mesuré</div>
      <div v-if="state?.result" class="bt-actions">
        <NButton variant="secondary" size="sm" @click="exportAs('html')"><Download :size="13" /> HTML</NButton>
        <NButton variant="secondary" size="sm" @click="exportAs('txt')">TXT</NButton>
        <NButton variant="secondary" size="sm" @click="exportAs('json')">JSON</NButton>
      </div>
    </div>
    <p class="bt-intro">
      Débranchez le chargeur, lancez le test et laissez le portable allumé : la charge, la puissance consommée et la tension
      sont relevées toutes les 30 secondes. Le résultat donne l'autonomie réelle et la capacité que la batterie fournit
      vraiment, à comparer à ce qu'elle annonce. La veille est suspendue pendant le test ; rien n'est modifié sur le PC.
    </p>

    <div v-if="!running" class="bt-start">
      <label>Arrêter à
        <select v-model.number="stopAt" class="bt-select">
          <option :value="50">50 % (court)</option>
          <option :value="30">30 %</option>
          <option :value="20">20 % (recommandé)</option>
          <option :value="10">10 % (le plus précis)</option>
        </select>
      </label>
      <NButton variant="primary" size="sm" :loading="starting" @click="start">Lancer le test</NButton>
    </div>

    <div v-if="state?.error" class="bt-error"><AlertTriangle :size="14" /> {{ state.error }}</div>
    <JobInline kind="battery-test" />

    <div v-if="running && last" class="bt-live">
      <span><strong>{{ last.percent ?? "—" }} %</strong> restants</span>
      <span v-if="last.rate_mw"><strong>{{ (last.rate_mw / 1000).toFixed(1).replace(".", ",") }} W</strong> consommés</span>
      <span v-if="last.voltage_mv"><strong>{{ (last.voltage_mv / 1000).toFixed(2) }} V</strong></span>
      <span>{{ state?.samples.length }} relevé(s)</span>
    </div>

    <svg v-if="chart" class="bt-chart" :viewBox="`0 0 ${chart.width} ${chart.height}`" role="img" aria-label="Courbe de décharge">
      <g v-for="t in chart.yTicks" :key="t.label">
        <line :x1="36" :x2="chart.width - 8" :y1="t.y" :y2="t.y" class="bt-grid" />
        <text :x="32" :y="t.y + 4" class="bt-tick" text-anchor="end">{{ t.label }}</text>
      </g>
      <text v-for="t in chart.xTicks" :key="t.x" :x="t.x" :y="chart.height - 6" class="bt-tick" text-anchor="middle">{{ t.label }}</text>
      <polyline :points="chart.points" class="bt-line" />
    </svg>

    <template v-if="state?.result">
      <div class="bt-verdict" :class="`bt-${state.result.verdict_level}`">
        <NBadge :variant="state.result.verdict_level === 'ok' ? 'success' : state.result.verdict_level === 'warn' ? 'warning' : state.result.verdict_level === 'bad' ? 'danger' : 'neutral'">
          {{ state.result.verdict_level === 'ok' ? 'Bon' : state.result.verdict_level === 'warn' ? 'Prudence' : state.result.verdict_level === 'bad' ? 'À remplacer' : 'Non concluant' }}
        </NBadge>
        <span>{{ state.result.verdict }}</span>
      </div>
      <ul v-if="state.result.notes.length" class="bt-notes"><li v-for="(n, i) in state.result.notes" :key="i">{{ n }}</li></ul>
      <div class="bt-grid-rows">
        <div v-for="[k, v] in resultRows(state.result)" :key="k" class="bt-row"><span>{{ k }}</span><strong>{{ v }}</strong></div>
      </div>
    </template>
  </div>
</template>

<style scoped>
.bt { display: flex; flex-direction: column; gap: 10px; }
.bt-head { display: flex; align-items: center; justify-content: space-between; gap: 10px; flex-wrap: wrap; }
.bt-head .block-title { display: flex; align-items: center; gap: 6px; margin: 0; }
.bt-actions { display: flex; gap: 6px; }
.bt-intro { margin: 0; font-size: 12px; color: var(--text-secondary); line-height: 1.5; }
.bt-start { display: flex; align-items: center; gap: 12px; flex-wrap: wrap; font-size: 12px; color: var(--text-primary); }
.bt-select { margin-left: 6px; height: 30px; padding: 0 8px; border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--bg-tertiary); color: var(--text-primary); font-size: 12px; }
.bt-error { display: flex; gap: 8px; align-items: center; font-size: 12px; color: var(--danger); }
.bt-live { display: flex; gap: 18px; flex-wrap: wrap; font-size: 12px; color: var(--text-secondary); }
.bt-live strong { color: var(--text-primary); }
.bt-chart { width: 100%; max-width: 620px; height: auto; }
.bt-grid { stroke: var(--border); stroke-width: 1; }
.bt-tick { font-size: 10px; fill: var(--text-muted); }
.bt-line { fill: none; stroke: var(--accent-primary); stroke-width: 2; }
.bt-verdict { display: flex; gap: 8px; align-items: flex-start; font-size: 12.5px; color: var(--text-primary); }
.bt-notes { margin: 0 0 0 18px; padding: 0; font-size: 12px; color: var(--text-secondary); }
.bt-grid-rows { display: grid; grid-template-columns: repeat(auto-fill, minmax(280px, 1fr)); gap: 2px 18px; }
.bt-row { display: flex; justify-content: space-between; gap: 10px; font-size: 12px; padding: 3px 0; border-bottom: 1px dashed var(--border); color: var(--text-secondary); }
.bt-row strong { color: var(--text-primary); text-align: right; }
</style>
