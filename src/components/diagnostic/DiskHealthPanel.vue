<script setup lang="ts">
/** Santé détaillée des disques : table SMART complète, NVMe, boîtiers USB, export. */
import { onMounted, ref } from "vue";
import { invoke, isTauriContext } from "@/utils/invoke";
import NButton from "@/components/ui/NButton.vue";
import NBadge from "@/components/ui/NBadge.vue";
import NSpinner from "@/components/ui/NSpinner.vue";
import NCollapse from "@/components/ui/NCollapse.vue";
import { useNotificationStore } from "@/stores/notifications";
import { AlertTriangle, Download, HeartPulse, RefreshCw } from "lucide-vue-next";
import { saveTextFile } from "@/utils/saveReport";
import NModal from "@/components/ui/NModal.vue";
import JobInline from "@/components/shared/JobInline.vue";
import {
  healthHtml, summaryRows, sizeLabel, LEVEL_LABEL, LEVEL_VARIANT,
  type CapacityCandidate, type CapacityResult, type DiskHealth, type Trust,
} from "@/utils/diskHealthFormat";

const notify = useNotificationStore();
const disks = ref<DiskHealth[]>([]);
const loading = ref(false);
const error = ref("");
const loaded = ref(false);

// ── Test de capacité réelle (disques externes uniquement) ──
const candidates = ref<CapacityCandidate[]>([]);
const capacity = ref<Record<number, CapacityResult>>({});
const trustAfter = ref<Record<number, Trust>>({});
const testTarget = ref<{ disk: DiskHealth; cand: CapacityCandidate } | null>(null);
const typed = ref("");
const testing = ref(false);

function candidateFor(d: DiskHealth): CapacityCandidate | undefined {
  return candidates.value.find((c) => c.number === d.index);
}
function trustOf(d: DiskHealth): Trust | null {
  return trustAfter.value[d.index] ?? d.trust;
}
function askTest(d: DiskHealth) {
  const cand = candidateFor(d);
  if (!cand) return;
  typed.value = "";
  testTarget.value = { disk: d, cand };
}
async function runTest() {
  const t = testTarget.value;
  if (!t || testing.value) return;
  testing.value = true;
  try {
    const r = await invoke<CapacityResult>("disk_capacity_test", { identity: t.cand.identity, confirmation: typed.value });
    capacity.value = { ...capacity.value, [t.disk.index]: r };
    testTarget.value = null;
    try {
      trustAfter.value = { ...trustAfter.value, [t.disk.index]: await invoke<Trust>("disk_trust_after_test", {
        model: t.disk.model, serial: t.disk.serial, bus: t.disk.bus, sizeBytes: t.disk.size_bytes,
        healthRead: t.disk.verdict_level !== "unknown", healthLevel: t.disk.verdict_level,
        capacity: { declared_bytes: r.declared_bytes, validated_bytes: r.validated_bytes, verdict_level: r.verdict_level },
      }) };
    } catch { /* l'indice garde sa valeur d'avant test */ }
    if (r.verdict_level === "bad") notify.error("Test de capacité", r.verdict);
    else if (r.verdict_level === "ok") notify.success("Test de capacité", r.verdict);
    else notify.warning("Test de capacité", r.verdict);
  } catch (e: unknown) {
    notify.error("Test de capacité", e instanceof Error ? e.message : String(e));
  } finally {
    testing.value = false;
  }
}

async function load() {
  loading.value = true;
  error.value = "";
  try {
    disks.value = await invoke<DiskHealth[]>("get_disks_health");
    candidates.value = await invoke<CapacityCandidate[]>("disk_capacity_candidates").catch(() => []);
    loaded.value = true;
  } catch (e: unknown) {
    disks.value = [];
    error.value = isTauriContext() ? (e instanceof Error ? e.message : String(e)) : "Lecture disponible dans l'application uniquement.";
  } finally {
    loading.value = false;
  }
}

function stamp(): string {
  return new Date().toISOString().slice(0, 10);
}

async function exportAs(format: "txt" | "html" | "json") {
  try {
    let content: string;
    if (format === "txt") content = await invoke<string>("get_disks_health_report");
    else if (format === "json") content = JSON.stringify(disks.value, null, 2);
    else content = healthHtml(disks.value, "Rapport NiTriTe", new Date().toLocaleString("fr-FR"));
    const path = await saveTextFile(`sante-disques-${stamp()}.${format}`, content, format);
    if (path) notify.success("Rapport enregistré", path);
  } catch (e: unknown) {
    notify.error("Export impossible", e instanceof Error ? e.message : String(e));
  }
}

onMounted(load);
</script>

<template>
  <section class="dh">
    <header class="dh-head">
      <div class="dh-title"><HeartPulse :size="16" /> Santé détaillée des disques</div>
      <div class="dh-actions">
        <NButton variant="ghost" size="sm" :loading="loading" @click="load"><RefreshCw :size="13" /> Relire</NButton>
        <NButton variant="secondary" size="sm" :disabled="!loaded" @click="exportAs('html')"><Download :size="13" /> HTML</NButton>
        <NButton variant="secondary" size="sm" :disabled="!loaded" @click="exportAs('txt')">TXT</NButton>
        <NButton variant="secondary" size="sm" :disabled="!loaded" @click="exportAs('json')">JSON</NButton>
      </div>
    </header>
    <p class="dh-intro">
      Valeurs lues directement sur chaque disque, boîtiers USB compris. Une valeur que le disque ne fournit pas est
      indiquée « non fourni », jamais remplacée.
    </p>

    <div v-if="loading && !loaded" class="dh-state"><NSpinner :size="15" /> Lecture des disques…</div>
    <div v-else-if="error" class="dh-state dh-err"><AlertTriangle :size="14" /> {{ error }}</div>
    <div v-else-if="loaded && disks.length === 0" class="dh-state">Aucun disque physique détecté.</div>

    <article v-for="d in disks" :key="d.index" class="dh-disk" :class="`dh-disk--${d.verdict_level}`">
      <div class="dh-disk-head">
        <div class="dh-disk-name">
          <strong>Disque {{ d.index }} — {{ d.model || "modèle inconnu" }}</strong>
          <span class="dh-muted">{{ sizeLabel(d.size_bytes) }}</span>
        </div>
        <NBadge :variant="LEVEL_VARIANT[d.verdict_level]">{{ LEVEL_LABEL[d.verdict_level] }}</NBadge>
      </div>
      <div class="dh-verdict">{{ d.verdict }}</div>

      <div v-if="trustOf(d)" class="dh-trust">
        <div class="dh-trust-head">
          <span>Indice de confiance</span>
          <NBadge :variant="LEVEL_VARIANT[trustOf(d)!.level]">{{ trustOf(d)!.score }} / 100 — {{ trustOf(d)!.label }}</NBadge>
          <NButton v-if="candidateFor(d)" variant="secondary" size="sm" @click="askTest(d)">Tester la capacité réelle</NButton>
        </div>
        <ul><li v-for="(r, i) in trustOf(d)!.reasons" :key="i">{{ r }}</li></ul>
        <div v-if="capacity[d.index]" class="dh-cap" :class="`dh-cap--${capacity[d.index].verdict_level}`">
          <strong>{{ capacity[d.index].verdict }}</strong>
          <div class="dh-map" :title="`${capacity[d.index].ok} bloc(s) validés, ${capacity[d.index].failed} en échec, ${capacity[d.index].skipped} non testés`">
            <span v-for="(p, i) in capacity[d.index].points" :key="i" :class="`dh-pt dh-pt--${p}`" />
          </div>
        </div>
      </div>
      <ul v-if="d.problems.length" class="dh-problems">
        <li v-for="(p, i) in d.problems" :key="i">{{ p }}</li>
      </ul>
      <ul v-if="d.notes.length" class="dh-notes">
        <li v-for="(p, i) in d.notes" :key="i">{{ p }}</li>
      </ul>

      <div class="dh-grid">
        <div v-for="r in summaryRows(d)" :key="r.label" class="dh-row">
          <span class="dh-label">{{ r.label }}</span>
          <span class="dh-value" :class="r.level ? `dh-${r.level}` : ''">{{ r.value }}</span>
        </div>
      </div>

      <NCollapse v-if="d.attributes.length" :title="`Table SMART complète (${d.attributes.length} attributs)`" :storage-key="`disk-health-attrs-${d.index}`" :default-open="false" variant="subtle">
        <div class="dh-table-wrap">
          <table class="dh-table">
            <thead>
              <tr><th>ID</th><th>Attribut</th><th>Actuel</th><th>Pire</th><th>Seuil</th><th>Valeur brute</th><th>Hexa</th></tr>
            </thead>
            <tbody>
              <tr v-for="a in d.attributes" :key="a.id" :class="a.status !== 'ok' ? `dh-tr-${a.status}` : ''">
                <td>{{ a.id }}</td>
                <td>{{ a.name }}<span v-if="a.prefail" class="dh-muted" title="Passer sous le seuil annonce une panne"> · pré-panne</span></td>
                <td>{{ a.current }}</td>
                <td>{{ a.worst }}</td>
                <td>{{ a.threshold ?? "—" }}</td>
                <td>{{ a.raw_display }}</td>
                <td><code>{{ a.raw_hex }}</code></td>
              </tr>
            </tbody>
          </table>
        </div>
      </NCollapse>
    </article>

    <NModal :open="testTarget !== null" title="Tester la capacité réelle" width="560px" @close="testing ? null : (testTarget = null)">
      <div v-if="testTarget" class="dh-modal">
        <p><strong>{{ testTarget.cand.name }}</strong> — {{ sizeLabel(testTarget.cand.size) }} annoncés (disque {{ testTarget.cand.number }}).</p>
        <ul>
          <li>Des blocs répartis sur tout le disque sont lus, remplacés par un motif, relus, puis <strong>remis à l'identique</strong>.</li>
          <li>Les blocs d'origine sont d'abord consignés dans le dossier de NiTriTe : ils sont remis même en cas d'arrêt ou de plantage.</li>
          <li>Le disque est démonté le temps du test (quelques minutes) : fermez les fichiers ouverts dessus et ne le débranchez pas.</li>
          <li>Sur un disque contrefait, les données qu'il contient sont de toute façon déjà compromises.</li>
        </ul>
        <label class="dh-confirm">Pour confirmer, tapez <code>{{ testTarget.cand.confirmation }}</code>
          <input v-model="typed" type="text" autocomplete="off" spellcheck="false" :disabled="testing" />
        </label>
        <JobInline kind="capacity-test" />
        <div class="dh-modal-actions">
          <NButton variant="ghost" size="sm" :disabled="testing" @click="testTarget = null">Annuler</NButton>
          <NButton variant="warning" size="sm" :loading="testing" :disabled="typed.trim().toLowerCase() !== testTarget.cand.confirmation.toLowerCase()" @click="runTest">Lancer le test</NButton>
        </div>
      </div>
    </NModal>
  </section>
</template>

<style scoped>
.dh { display: flex; flex-direction: column; gap: 10px; margin-bottom: 16px; }
.dh-head { display: flex; align-items: center; justify-content: space-between; gap: 10px; flex-wrap: wrap; }
.dh-title { display: flex; align-items: center; gap: 8px; font-size: 14px; font-weight: 700; color: var(--text-primary); }
.dh-actions { display: flex; gap: 6px; flex-wrap: wrap; }
.dh-intro { margin: 0; font-size: 12px; color: var(--text-secondary); }
.dh-state { display: flex; align-items: center; gap: 8px; font-size: 12px; color: var(--text-secondary); }
.dh-err { color: var(--danger); }
.dh-disk { border: 1px solid var(--border); border-left-width: 4px; border-radius: var(--radius-sm); padding: 12px 14px; background: var(--bg-secondary); }
.dh-disk--ok { border-left-color: var(--success); }
.dh-disk--warn { border-left-color: var(--warning); }
.dh-disk--bad { border-left-color: var(--danger); }
.dh-disk--unknown { border-left-color: var(--text-muted); }
.dh-disk-head { display: flex; align-items: center; justify-content: space-between; gap: 10px; }
.dh-disk-name { display: flex; align-items: baseline; gap: 8px; flex-wrap: wrap; min-width: 0; font-size: 13px; color: var(--text-primary); overflow-wrap: anywhere; }
.dh-muted { color: var(--text-muted); font-size: 11.5px; font-weight: 400; }
.dh-verdict { font-size: 12.5px; color: var(--text-primary); margin-top: 4px; }
.dh-problems, .dh-notes { margin: 6px 0 0 18px; padding: 0; font-size: 12px; }
.dh-problems { color: var(--warning); }
.dh-disk--bad .dh-problems { color: var(--danger); }
.dh-notes { color: var(--text-secondary); }
.dh-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(260px, 1fr)); gap: 2px 18px; margin: 10px 0 8px; }
.dh-row { display: flex; justify-content: space-between; gap: 10px; font-size: 12px; padding: 3px 0; border-bottom: 1px dashed var(--border); }
.dh-label { color: var(--text-secondary); }
.dh-value { color: var(--text-primary); font-weight: 600; text-align: right; overflow-wrap: anywhere; }
.dh-warn { color: var(--warning); }
.dh-bad { color: var(--danger); }
.dh-trust { margin-top: 10px; padding: 8px 10px; border: 1px solid var(--border); border-radius: var(--radius-sm); font-size: 12px; color: var(--text-secondary); }
.dh-trust-head { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; color: var(--text-primary); font-weight: 600; }
.dh-trust-head .n-btn, .dh-trust-head button:last-child { margin-left: auto; }
.dh-trust ul { margin: 6px 0 0 18px; padding: 0; }
.dh-cap { margin-top: 8px; color: var(--text-primary); }
.dh-cap--bad strong { color: var(--danger); }
.dh-cap--ok strong { color: var(--success); }
.dh-map { display: flex; flex-wrap: wrap; gap: 2px; margin-top: 6px; }
.dh-pt { width: 8px; height: 8px; border-radius: 1px; background: var(--text-muted); }
.dh-pt--ok { background: var(--success); }
.dh-pt--mismatch, .dh-pt--write_error, .dh-pt--restore_failed { background: var(--danger); }
.dh-pt--read_error { background: var(--warning); }
.dh-modal { font-size: 12.5px; color: var(--text-primary); display: flex; flex-direction: column; gap: 10px; }
.dh-modal p { margin: 0; }
.dh-modal ul { margin: 0 0 0 18px; padding: 0; color: var(--text-secondary); line-height: 1.5; }
.dh-confirm { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.dh-confirm input { height: 30px; width: 90px; padding: 0 8px; border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--bg-tertiary); color: var(--text-primary); }
.dh-modal-actions { display: flex; justify-content: flex-end; gap: 8px; }
.dh-table-wrap { overflow-x: auto; }
.dh-table { width: 100%; border-collapse: collapse; font-size: 11.5px; min-width: 620px; }
.dh-table th, .dh-table td { padding: 4px 8px; text-align: left; border-bottom: 1px solid var(--border); color: var(--text-primary); white-space: nowrap; }
.dh-table td:nth-child(2) { white-space: normal; }
.dh-table th { color: var(--text-secondary); font-weight: 600; }
.dh-tr-warn td { background: rgba(245, 158, 11, 0.1); }
.dh-tr-bad td { background: rgba(239, 68, 68, 0.12); }
</style>
