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
import { healthHtml, summaryRows, sizeLabel, LEVEL_LABEL, LEVEL_VARIANT, type DiskHealth } from "@/utils/diskHealthFormat";

const notify = useNotificationStore();
const disks = ref<DiskHealth[]>([]);
const loading = ref(false);
const error = ref("");
const loaded = ref(false);

async function load() {
  loading.value = true;
  error.value = "";
  try {
    disks.value = await invoke<DiskHealth[]>("get_disks_health");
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
.dh-table-wrap { overflow-x: auto; }
.dh-table { width: 100%; border-collapse: collapse; font-size: 11.5px; min-width: 620px; }
.dh-table th, .dh-table td { padding: 4px 8px; text-align: left; border-bottom: 1px solid var(--border); color: var(--text-primary); white-space: nowrap; }
.dh-table td:nth-child(2) { white-space: normal; }
.dh-table th { color: var(--text-secondary); font-weight: 600; }
.dh-tr-warn td { background: rgba(245, 158, 11, 0.1); }
.dh-tr-bad td { background: rgba(239, 68, 68, 0.12); }
</style>
