<script setup lang="ts">
/** Clonage disque à disque : toutes les partitions, vers un disque plus grand ou plus petit. */
import { computed, onMounted, ref, watch } from "vue";
import { invoke, isTauriContext } from "@/utils/invoke";
import NButton from "@/components/ui/NButton.vue";
import NBadge from "@/components/ui/NBadge.vue";
import NSpinner from "@/components/ui/NSpinner.vue";
import JobInline from "@/components/shared/JobInline.vue";
import { useNotificationStore } from "@/stores/notifications";
import { AlertTriangle, ArrowRight, CheckCircle, Download, HardDrive, Play, RefreshCw, XCircle } from "lucide-vue-next";
import { saveTextFile } from "@/utils/saveReport";
import {
  METHOD_LABEL, diskLabel, duration, partName, reportText, sizeChange, sizeLabel, verifiedLabel,
  type CloneDisk, type CloneReport, type PlanView,
} from "@/utils/diskCloneFormat";

const notify = useNotificationStore();
const disks = ref<CloneDisk[]>([]);
const loading = ref(false);
const error = ref("");
const sourceId = ref("");
const targetId = ref("");
const view = ref<PlanView | null>(null);
const planning = ref(false);
const typed = ref("");
const understood = ref(false);
const running = ref(false);
const report = ref<CloneReport | null>(null);
const reportNames = ref({ source: "", target: "" });

const source = computed(() => disks.value.find((d) => d.id === sourceId.value) ?? null);
const target = computed(() => disks.value.find((d) => d.id === targetId.value) ?? null);
const targets = computed(() => disks.value.filter((d) => d.id !== sourceId.value));
const canStart = computed(() =>
  !!view.value?.plan && understood.value && typed.value.trim() === view.value.confirmation && !running.value,
);

async function load() {
  if (!isTauriContext()) return;
  loading.value = true;
  error.value = "";
  try {
    disks.value = await invoke<CloneDisk[]>("disk_clone_inventory");
    if (!disks.value.some((d) => d.id === sourceId.value)) sourceId.value = "";
    if (!disks.value.some((d) => d.id === targetId.value)) targetId.value = "";
  } catch (e) {
    error.value = String(e);
  } finally {
    loading.value = false;
  }
}

watch([sourceId, targetId], async () => {
  view.value = null;
  typed.value = "";
  understood.value = false;
  if (!sourceId.value || !targetId.value) return;
  planning.value = true;
  try {
    view.value = await invoke<PlanView>("disk_clone_plan", { sourceId: sourceId.value, targetId: targetId.value });
  } catch (e) {
    view.value = { plan: null, error: String(e), confirmation: "" };
  } finally {
    planning.value = false;
  }
});

async function start() {
  if (!canStart.value || !source.value || !target.value) return;
  running.value = true;
  report.value = null;
  reportNames.value = { source: diskLabel(source.value), target: diskLabel(target.value) };
  try {
    const r = await invoke<CloneReport>("disk_clone_start", { sourceId: sourceId.value, targetId: targetId.value, confirmation: typed.value });
    report.value = r;
    if (r.cancelled) notify.warning("Clonage arrêté", r.message);
    else if (r.success) notify.success("Clonage terminé", r.message);
    else notify.error("Clonage", r.message);
  } catch (e) {
    notify.error("Clonage refusé", String(e));
  } finally {
    running.value = false;
    typed.value = "";
    understood.value = false;
    await load();
  }
}

async function exportReport() {
  if (!report.value) return;
  const when = new Date().toLocaleString("fr-FR");
  await saveTextFile(`clonage-${new Date().toISOString().slice(0, 10)}.txt`, reportText(report.value, reportNames.value.source, reportNames.value.target, when), "txt");
}

onMounted(load);
</script>

<template>
  <div class="dc">
    <div class="dc-banner info">
      <HardDrive :size="14" />
      <span>
        Copie <strong>toutes les partitions</strong> (démarrage EFI ou MBR, Windows, récupération, données — NTFS, FAT32, exFAT) vers un autre
        disque, plus grand ou plus petit, interne ou en boîtier USB. Le disque source n'est <strong>jamais modifié</strong> : il n'est ouvert qu'en lecture
        (si c'est le disque du Windows en marche, Windows crée un instantané temporaire le temps de la copie, puis le supprime).
      </span>
    </div>

    <div class="dc-toolbar">
      <NButton variant="ghost" size="sm" :loading="loading" :disabled="running" @click="load"><RefreshCw :size="13" /> Actualiser les disques</NButton>
      <span v-if="!loading" class="dc-muted">{{ disks.length }} disque(s)</span>
    </div>
    <div v-if="error" class="dc-banner danger"><XCircle :size="14" /><span>{{ error }}</span></div>
    <div v-if="loading" class="dc-loading"><NSpinner :size="20" /> Lecture des disques…</div>

    <div v-else class="dc-pick">
      <label class="dc-field">
        <span class="dc-label">1. Disque à copier (source)</span>
        <select v-model="sourceId" class="dc-select" :disabled="running">
          <option value="">— choisir —</option>
          <option v-for="d in disks" :key="d.id" :value="d.id" :disabled="!!d.source_refusal">
            {{ diskLabel(d) }}{{ d.source_refusal ? ` — ${d.source_refusal}` : "" }}
          </option>
        </select>
      </label>
      <ArrowRight :size="18" class="dc-arrow" />
      <label class="dc-field">
        <span class="dc-label">2. Disque à écraser (cible)</span>
        <select v-model="targetId" class="dc-select" :disabled="running || !sourceId">
          <option value="">— choisir —</option>
          <option v-for="d in targets" :key="d.id" :value="d.id">{{ diskLabel(d) }}</option>
        </select>
      </label>
    </div>

    <div v-if="source" class="dc-parts">
      <span class="dc-muted">Contenu de la source :</span>
      <span v-for="p in source.partitions" :key="p.number" class="dc-chip">
        {{ partName(p) }} · {{ p.fs || (p.kind === "msr" ? "vide" : "format non reconnu") }} · {{ sizeLabel(p.size) }}<template v-if="p.used != null"> ({{ sizeLabel(p.used) }} occupés)</template>
      </span>
    </div>

    <div v-if="planning" class="dc-loading"><NSpinner :size="18" /> Calcul du plan…</div>

    <div v-if="view?.error" class="dc-banner danger"><XCircle :size="14" /><span>{{ view.error }}</span></div>

    <template v-if="view?.plan && target">
      <h4 class="dc-h">Ce qui sera créé sur le disque {{ target.number }} ({{ sizeLabel(target.size) }})</h4>
      <div class="dc-table-wrap">
        <table class="dc-table">
          <thead><tr><th>Partition</th><th>Format</th><th>Taille sur la cible</th><th>Évolution</th><th>Méthode</th></tr></thead>
          <tbody>
            <tr v-for="p in view.plan.parts" :key="p.source_number">
              <td>{{ partName(p) }}</td>
              <td>{{ p.fs || "—" }}</td>
              <td>{{ sizeLabel(p.size) }}</td>
              <td>{{ sizeChange(p) }}</td>
              <td>{{ METHOD_LABEL[p.method] }}</td>
            </tr>
          </tbody>
        </table>
      </div>
      <p class="dc-muted">
        À copier : environ {{ sizeLabel(view.plan.bytes_to_copy) }}.
        <template v-if="view.plan.unallocated > 8 * 1024 * 1024"> Espace laissé libre en fin de disque : {{ sizeLabel(view.plan.unallocated) }}.</template>
      </p>
      <div v-for="(w, i) in view.plan.warnings" :key="i" class="dc-banner warning"><AlertTriangle :size="14" /><span>{{ w }}</span></div>

      <div class="dc-confirm">
        <div class="dc-banner danger">
          <AlertTriangle :size="14" />
          <span><strong>Tout le contenu de « {{ diskLabel(target) }} » sera définitivement effacé.</strong> Vérifiez le numéro, le modèle et la taille.</span>
        </div>
        <label class="dc-check"><input v-model="understood" type="checkbox" :disabled="running" /> J'ai vérifié que la cible est le bon disque et qu'elle ne contient rien à garder.</label>
        <label class="dc-field">
          <span class="dc-label">Pour autoriser, tapez exactement : <code>{{ view.confirmation }}</code></span>
          <input v-model="typed" class="dc-input" :disabled="running" :placeholder="view.confirmation" autocomplete="off" spellcheck="false" />
        </label>
        <NButton variant="danger" :disabled="!canStart" :loading="running" @click="start"><Play :size="14" /> Lancer le clonage</NButton>
      </div>
    </template>

    <JobInline kind="disk-clone" />

    <div v-if="report" class="dc-report">
      <div class="dc-report-head">
        <CheckCircle v-if="report.success" :size="18" class="ok" />
        <AlertTriangle v-else :size="18" class="bad" />
        <strong>{{ report.cancelled ? "Clonage arrêté" : report.success ? "Clonage réussi" : "Clonage terminé avec des anomalies" }}</strong>
        <span class="dc-muted">{{ duration(report.duration_secs) }}</span>
        <NButton variant="ghost" size="sm" style="margin-left:auto" @click="exportReport"><Download :size="13" /> Compte rendu (TXT)</NButton>
      </div>
      <p>{{ report.message }}</p>
      <div class="dc-table-wrap">
        <table class="dc-table">
          <thead><tr><th>Partition</th><th>Méthode</th><th>Copié</th><th>Vérification</th><th>État</th></tr></thead>
          <tbody>
            <template v-for="p in report.parts" :key="p.source_number">
              <tr>
                <td>{{ p.source_number }}{{ p.label ? ` — ${p.label}` : "" }} ({{ sizeLabel(p.size) }})</td>
                <td>{{ p.method }}</td>
                <td>{{ p.bytes_copied ? sizeLabel(p.bytes_copied) : "—" }}<template v-if="p.files"> · {{ p.files }} fichiers</template></td>
                <td>{{ p.bytes_copied || p.verified ? verifiedLabel(p.verified) : "—" }}</td>
                <td><NBadge :variant="p.ok ? 'success' : 'danger'">{{ p.ok ? "OK" : "À vérifier" }}</NBadge></td>
              </tr>
              <tr v-if="p.note || p.bytes_unreadable || p.error_count" class="dc-detail">
                <td colspan="5">
                  <div v-if="p.bytes_unreadable">{{ sizeLabel(p.bytes_unreadable) }} illisibles sur la source (remplacés par des zéros sur la copie).</div>
                  <div v-if="p.note">{{ p.note }}</div>
                  <div v-if="p.error_count">{{ p.error_count }} élément(s) non copié(s) :</div>
                  <ul v-if="p.errors.length"><li v-for="(e, i) in p.errors" :key="i">{{ e }}</li></ul>
                </td>
              </tr>
            </template>
          </tbody>
        </table>
      </div>
      <p><strong>Démarrage :</strong> {{ report.boot || "—" }}</p>
      <ul v-if="report.warnings.length" class="dc-muted"><li v-for="(w, i) in report.warnings" :key="i">{{ w }}</li></ul>
    </div>
  </div>
</template>

<style scoped>
.dc { display: flex; flex-direction: column; gap: 12px; }
.dc-banner { display: flex; gap: 8px; align-items: flex-start; padding: 10px 12px; border-radius: 8px; font-size: 13px; line-height: 1.45; }
.dc-banner svg { flex-shrink: 0; margin-top: 2px; }
.dc-banner.info { background: var(--info-muted); color: var(--info); border: 1px solid color-mix(in srgb, var(--info) 30%, transparent); }
.dc-banner.warning { background: var(--warning-muted); color: var(--warning); border: 1px solid color-mix(in srgb, var(--warning) 30%, transparent); }
.dc-banner.danger { background: var(--danger-muted); color: var(--danger); border: 1px solid color-mix(in srgb, var(--danger) 30%, transparent); }
.dc-toolbar { display: flex; align-items: center; gap: 10px; }
.dc-muted { color: var(--text-muted); font-size: 12px; }
.dc-loading { display: flex; align-items: center; gap: 8px; color: var(--text-muted); font-size: 13px; }
.dc-pick { display: grid; grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr); gap: 12px; align-items: end; }
.dc-arrow { color: var(--text-muted); margin-bottom: 9px; }
.dc-field { display: flex; flex-direction: column; gap: 5px; min-width: 0; }
.dc-label { font-size: 12px; font-weight: 600; color: var(--text-secondary); }
.dc-select, .dc-input { width: 100%; min-width: 0; padding: 8px 10px; border-radius: 8px; border: 1px solid var(--border); background: var(--bg-secondary); color: var(--text-primary); font-size: 13px; }
.dc-input { font-family: Consolas, monospace; max-width: 320px; }
.dc-parts { display: flex; flex-wrap: wrap; gap: 6px; align-items: center; }
.dc-chip { font-size: 12px; padding: 3px 8px; border-radius: 999px; background: var(--bg-tertiary); color: var(--text-secondary); border: 1px solid var(--border); }
.dc-h { margin: 6px 0 0; font-size: 14px; }
.dc-table-wrap { overflow-x: auto; }
.dc-table { width: 100%; border-collapse: collapse; font-size: 13px; }
.dc-table th, .dc-table td { text-align: left; padding: 7px 10px; border-bottom: 1px solid var(--border); vertical-align: top; }
.dc-table th { font-size: 12px; color: var(--text-muted); font-weight: 600; white-space: nowrap; }
.dc-detail td { font-size: 12px; color: var(--text-secondary); background: var(--bg-secondary); overflow-wrap: anywhere; }
.dc-detail ul { margin: 4px 0 0 18px; padding: 0; }
.dc-confirm { display: flex; flex-direction: column; gap: 10px; align-items: flex-start; padding: 12px; border: 1px solid color-mix(in srgb, var(--danger) 35%, transparent); border-radius: 10px; }
.dc-confirm .dc-banner { align-self: stretch; }
.dc-check { display: flex; gap: 8px; align-items: flex-start; font-size: 13px; cursor: pointer; }
.dc-report { display: flex; flex-direction: column; gap: 8px; padding: 12px; border: 1px solid var(--border); border-radius: 10px; font-size: 13px; }
.dc-report p { margin: 0; }
.dc-report-head { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.ok { color: var(--success); }
.bad { color: var(--danger); }
@media (max-width: 760px) {
  .dc-pick { grid-template-columns: minmax(0, 1fr); }
  .dc-arrow { display: none; }
}
</style>
