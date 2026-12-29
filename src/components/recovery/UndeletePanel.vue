<script setup lang="ts">
/** Fichiers supprimés : lecture directe de la table MFT d'un volume NTFS, puis copie vers un autre disque. */
import { computed, ref } from "vue";
import { invoke, invokeRaw } from "@/utils/invoke";
import NButton from "@/components/ui/NButton.vue";
import NBadge from "@/components/ui/NBadge.vue";
import JobInline from "@/components/shared/JobInline.vue";
import { useNotificationStore } from "@/stores/notifications";
import { AlertTriangle, Download, FolderOpen, Info, RotateCcw, Search } from "lucide-vue-next";
import { saveTextFile } from "@/utils/saveReport";
import {
  CHANCE_LABEL, CHANCE_VARIANT, STATUS_LABEL, canSelect, chanceHint, fileTimeLabel, filterFiles, reportText, sizeLabel, sortFiles,
  type RecoverReport, type ScanView, type SortKey,
} from "@/utils/undeleteFormat";

const props = defineProps<{ drives: string[] }>();
const notify = useNotificationStore();

const drive = ref("");
const nameFilter = ref("");
const hideLost = ref(true);
const scanning = ref(false);
const view = ref<ScanView | null>(null);
const search = ref("");
const sortKey = ref<SortKey>("chance");
const shown = ref(300);
const selected = ref<Set<number>>(new Set());
const destination = ref("");
const recovering = ref(false);
const report = ref<RecoverReport | null>(null);

const visible = computed(() => (view.value ? sortFiles(filterFiles(view.value.files, search.value), sortKey.value) : []));
const page = computed(() => visible.value.slice(0, shown.value));
const selectedSize = computed(() => (view.value?.files ?? []).filter((f) => selected.value.has(f.record)).reduce((s, f) => s + f.size, 0));
const sameDisk = computed(() => !!destination.value && !!drive.value && destination.value.trim().toUpperCase().startsWith(drive.value.toUpperCase().slice(0, 2)));
const canRecover = computed(() => selected.value.size > 0 && !!destination.value.trim() && !sameDisk.value && !recovering.value && !scanning.value);

async function scan() {
  if (!drive.value || scanning.value) return;
  scanning.value = true;
  report.value = null;
  selected.value = new Set();
  shown.value = 300;
  try {
    view.value = await invokeRaw<ScanView>("undelete_scan", { drive: drive.value, nameFilter: nameFilter.value, hideLost: hideLost.value });
    if (view.value.cancelled) notify.warning("Recherche arrêtée", "La liste ne couvre que la partie déjà lue.");
  } catch (e) {
    view.value = null;
    notify.error("Recherche impossible", String(e));
  } finally {
    scanning.value = false;
  }
}

function toggle(record: number) {
  const next = new Set(selected.value);
  if (next.has(record)) next.delete(record);
  else next.add(record);
  selected.value = next;
}
function selectVisible() {
  const next = new Set(selected.value);
  for (const f of visible.value) if (canSelect(f)) next.add(f.record);
  selected.value = next;
}

async function pickDestination() {
  const { open } = await import("@tauri-apps/plugin-dialog");
  const dir = await open({ directory: true, title: "Dossier où copier les fichiers récupérés (sur un AUTRE disque)" });
  if (typeof dir === "string") destination.value = dir;
}

async function recover() {
  if (!canRecover.value || !view.value) return;
  recovering.value = true;
  try {
    const r = await invokeRaw<RecoverReport>("undelete_recover", { drive: view.value.drive, records: [...selected.value], destination: destination.value.trim() });
    report.value = r;
    const summary = `${r.recovered} récupéré(s), ${r.suspect} douteux, ${r.wiped} vide(s), ${r.failed} en échec`;
    if (r.cancelled) notify.warning("Récupération arrêtée", summary);
    else if (r.suspect || r.wiped || r.failed) notify.warning("Récupération terminée", summary);
    else notify.success("Récupération terminée", summary);
  } catch (e) {
    notify.error("Récupération refusée", String(e));
  } finally {
    recovering.value = false;
  }
}

async function openFolder() {
  if (report.value?.folder) await invoke("open_in_explorer", { path: report.value.folder }).catch((e) => notify.error("Ouverture impossible", String(e)));
}
async function exportReport() {
  if (!report.value || !view.value) return;
  await saveTextFile(`fichiers-recuperes-${new Date().toISOString().slice(0, 10)}.txt`, reportText(report.value, view.value.drive, new Date().toLocaleString("fr-FR")), "txt");
}
</script>

<template>
  <div class="ud">
    <div class="ud-banner info">
      <Info :size="14" />
      <span>
        Retrouve les fichiers <strong>supprimés définitivement</strong> (corbeille vidée, Maj+Suppr) en lisant la table des fichiers du disque.
        Le disque analysé n'est ouvert qu'en lecture. <strong>Moins le disque a servi depuis la suppression, meilleures sont les chances</strong> :
        évitez d'y installer ou d'y copier quoi que ce soit.
      </span>
    </div>

    <div class="ud-row">
      <label class="ud-field">
        <span class="ud-label">Lecteur à analyser (NTFS)</span>
        <select v-model="drive" class="ud-input" :disabled="scanning || recovering">
          <option value="">— choisir —</option>
          <option v-for="d in props.drives" :key="d" :value="d">{{ d }}</option>
        </select>
      </label>
      <label class="ud-field ud-grow">
        <span class="ud-label">Nom ou extension recherché (facultatif)</span>
        <input v-model="nameFilter" class="ud-input" placeholder=".jpg, facture, rapport…" :disabled="scanning" @keyup.enter="scan" />
      </label>
      <label class="ud-check"><input v-model="hideLost" type="checkbox" :disabled="scanning" /> Masquer les fichiers déjà écrasés</label>
      <NButton variant="primary" :disabled="!drive || recovering" :loading="scanning" @click="scan"><Search :size="14" /> Rechercher</NButton>
    </div>

    <JobInline kind="undelete-scan" />

    <template v-if="view">
      <div v-for="(n, i) in view.notes" :key="i" class="ud-banner warning"><AlertTriangle :size="14" /><span>{{ n }}</span></div>
      <div v-if="view.truncated" class="ud-banner warning">
        <AlertTriangle :size="14" /><span>Plus de {{ view.files.length.toLocaleString("fr-FR") }} fichiers supprimés : la liste est coupée. Précisez un nom ou une extension puis relancez.</span>
      </div>
      <div class="ud-toolbar">
        <strong>{{ view.files.length.toLocaleString("fr-FR") }} fichier(s) supprimé(s)</strong>
        <span class="ud-muted">{{ view.records_read.toLocaleString("fr-FR") }} entrées lues sur {{ view.records_total.toLocaleString("fr-FR") }}</span>
        <input v-model="search" class="ud-input ud-search" placeholder="Filtrer la liste…" />
        <select v-model="sortKey" class="ud-input ud-sort" aria-label="Tri">
          <option value="chance">Meilleures chances d'abord</option>
          <option value="modified">Plus récents d'abord</option>
          <option value="size">Plus gros d'abord</option>
          <option value="name">Par nom</option>
        </select>
        <NButton variant="ghost" size="sm" @click="selectVisible">Tout cocher ({{ visible.filter(canSelect).length }})</NButton>
        <NButton v-if="selected.size" variant="ghost" size="sm" @click="selected = new Set()">Tout décocher</NButton>
      </div>

      <div v-if="!view.files.length" class="ud-empty">Aucun fichier supprimé retrouvé avec ces critères.</div>
      <div v-else class="ud-table-wrap">
        <table class="ud-table">
          <thead><tr><th></th><th>Nom</th><th>Dossier d'origine</th><th>Taille</th><th>Modifié le</th><th>État</th></tr></thead>
          <tbody>
            <tr v-for="f in page" :key="f.record" :class="{ off: !canSelect(f) }">
              <td><input type="checkbox" :checked="selected.has(f.record)" :disabled="!canSelect(f)" :aria-label="`Récupérer ${f.name}`" @change="toggle(f.record)" /></td>
              <td class="ud-name">{{ f.name }}</td>
              <td class="ud-folder">{{ f.folder || "(racine)" }}</td>
              <td class="ud-num">{{ sizeLabel(f.size) }}</td>
              <td class="ud-num">{{ fileTimeLabel(f.modified) }}</td>
              <td><NBadge :variant="CHANCE_VARIANT[f.chance]" :title="chanceHint(f)">{{ CHANCE_LABEL[f.chance] }}</NBadge></td>
            </tr>
          </tbody>
        </table>
        <NButton v-if="visible.length > shown" variant="ghost" size="sm" @click="shown += 500">Afficher 500 de plus ({{ (visible.length - shown).toLocaleString("fr-FR") }} restants)</NButton>
      </div>

      <div v-if="view.files.length" class="ud-recover">
        <div class="ud-row">
          <label class="ud-field ud-grow">
            <span class="ud-label">Dossier de destination — obligatoirement sur un AUTRE disque que {{ view.drive }}</span>
            <input v-model="destination" class="ud-input" placeholder="E:\Recuperation" :disabled="recovering" />
          </label>
          <NButton variant="secondary" :disabled="recovering" @click="pickDestination"><FolderOpen :size="14" /> Parcourir</NButton>
          <NButton variant="primary" :disabled="!canRecover" :loading="recovering" @click="recover">
            <RotateCcw :size="14" /> Récupérer {{ selected.size }} fichier(s) ({{ sizeLabel(selectedSize) }})
          </NButton>
        </div>
        <div v-if="sameDisk" class="ud-banner danger">
          <AlertTriangle :size="14" /><span>La destination est sur {{ view.drive }} : y écrire écraserait les fichiers supprimés à récupérer. Choisissez un autre disque (clé USB, disque externe).</span>
        </div>
      </div>
    </template>

    <JobInline kind="undelete" />

    <div v-if="report" class="ud-report">
      <div class="ud-toolbar">
        <strong>{{ report.recovered }} récupéré(s) · {{ report.suspect }} douteux · {{ report.wiped }} vide(s) · {{ report.failed }} en échec</strong>
        <span class="ud-muted">{{ sizeLabel(report.bytes) }} copiés{{ report.cancelled ? " — arrêté avant la fin" : "" }}</span>
        <NButton variant="ghost" size="sm" style="margin-left:auto" @click="openFolder"><FolderOpen :size="13" /> Ouvrir le dossier</NButton>
        <NButton variant="ghost" size="sm" @click="exportReport"><Download :size="13" /> Compte rendu (TXT)</NButton>
      </div>
      <div class="ud-table-wrap">
        <table class="ud-table">
          <thead><tr><th>Fichier</th><th>Résultat</th><th>Détail</th></tr></thead>
          <tbody>
            <tr v-for="(it, i) in report.items" :key="i">
              <td class="ud-name">{{ it.name }}</td>
              <td><NBadge :variant="it.status === 'ok' ? 'success' : it.status === 'suspect' ? 'warning' : 'danger'">{{ STATUS_LABEL[it.status] }}</NBadge></td>
              <td class="ud-folder">{{ it.detail }}</td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>
  </div>
</template>

<style scoped>
.ud { display: flex; flex-direction: column; gap: 12px; }
.ud-banner { display: flex; gap: 8px; align-items: flex-start; padding: 10px 12px; border-radius: 8px; font-size: 13px; line-height: 1.45; }
.ud-banner svg { flex-shrink: 0; margin-top: 2px; }
.ud-banner.info { background: var(--info-muted); color: var(--info); border: 1px solid color-mix(in srgb, var(--info) 30%, transparent); }
.ud-banner.warning { background: var(--warning-muted); color: var(--warning); border: 1px solid color-mix(in srgb, var(--warning) 30%, transparent); }
.ud-banner.danger { background: var(--danger-muted); color: var(--danger); border: 1px solid color-mix(in srgb, var(--danger) 30%, transparent); }
.ud-row { display: flex; flex-wrap: wrap; gap: 10px; align-items: flex-end; }
.ud-field { display: flex; flex-direction: column; gap: 5px; min-width: 150px; }
.ud-grow { flex: 1 1 240px; min-width: 0; }
.ud-label { font-size: 12px; font-weight: 600; color: var(--text-secondary); }
.ud-input { padding: 8px 10px; border-radius: 8px; border: 1px solid var(--border); background: var(--bg-secondary); color: var(--text-primary); font-size: 13px; min-width: 0; width: 100%; }
.ud-check { display: flex; gap: 6px; align-items: center; font-size: 13px; padding-bottom: 8px; cursor: pointer; }
.ud-toolbar { display: flex; flex-wrap: wrap; gap: 10px; align-items: center; font-size: 13px; }
.ud-search { width: 200px; }
.ud-sort { width: 220px; }
.ud-muted { color: var(--text-muted); font-size: 12px; }
.ud-empty { padding: 24px; text-align: center; color: var(--text-muted); font-size: 13px; }
.ud-table-wrap { overflow-x: auto; display: flex; flex-direction: column; gap: 8px; align-items: flex-start; }
.ud-table { width: 100%; border-collapse: collapse; font-size: 13px; }
.ud-table th, .ud-table td { text-align: left; padding: 6px 10px; border-bottom: 1px solid var(--border); vertical-align: top; }
.ud-table th { font-size: 12px; color: var(--text-muted); font-weight: 600; white-space: nowrap; }
.ud-table tr.off td { color: var(--text-muted); }
.ud-name { overflow-wrap: anywhere; min-width: 160px; }
.ud-folder { overflow-wrap: anywhere; color: var(--text-secondary); font-size: 12px; }
.ud-num { white-space: nowrap; }
.ud-table td:last-child :deep(*) { white-space: nowrap; }
.ud-recover { display: flex; flex-direction: column; gap: 10px; padding: 12px; border: 1px solid var(--border); border-radius: 10px; }
.ud-report { display: flex; flex-direction: column; gap: 10px; padding: 12px; border: 1px solid var(--border); border-radius: 10px; }
</style>
