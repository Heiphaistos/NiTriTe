<script setup lang="ts">
import { ref } from "vue";
import { invokeRaw } from "@/utils/invoke";
import { open as pickDir } from "@tauri-apps/plugin-dialog";
import { openPath } from "@tauri-apps/plugin-opener";
import { HardDrive, FolderOpen } from "lucide-vue-next";
import NButton from "@/components/ui/NButton.vue";
import NSpinner from "@/components/ui/NSpinner.vue";
import { useNotificationStore } from "@/stores/notifications";

interface SizeEntry { path: string; bytes: number }
interface Report { root: string; folders: SizeEntry[]; files: SizeEntry[]; files_scanned: number }

const notify = useNotificationStore();
const root = ref("C:\\");
const hideSystem = ref(true);
const busy = ref(false);
const report = ref<Report | null>(null);

const fmt = (b: number) => (b >= 1 << 30 ? (b / (1 << 30)).toFixed(2) + " Go" : (b / (1 << 20)).toFixed(1) + " Mo");

async function choose() {
  const d = await pickDir({ directory: true });
  if (typeof d === "string") root.value = d;
}
async function scan() {
  busy.value = true; report.value = null;
  try { report.value = await invokeRaw<Report>("scan_heavy_folders", { root: root.value, hideSystem: hideSystem.value }); }
  catch (e) { notify.error("Analyse impossible", String(e).slice(0, 160)); }
  busy.value = false;
}
const show = (p: string, isFile: boolean) => openPath(isFile ? p.replace(/[\\/][^\\/]*$/, "") : p);
</script>

<template>
  <div>
    <div class="info-banner"><HardDrive :size="14" /><div><strong>Gros dossiers</strong> — Liste les 50 plus gros dossiers et fichiers. Lecture seule : rien n'est supprimé.</div></div>
    <div class="toolbar">
      <input v-model="root" class="drive-select-sm" style="min-width:260px" :disabled="busy">
      <NButton variant="ghost" size="sm" :disabled="busy" @click="choose"><FolderOpen :size="13" /> Parcourir</NButton>
      <label style="font-size:13px"><input type="checkbox" v-model="hideSystem" :disabled="busy"> Masquer les dossiers système</label>
      <NButton variant="primary" size="sm" :loading="busy" @click="scan">Analyser</NButton>
    </div>
    <div v-if="busy" class="loading-state"><NSpinner :size="18" /><span>Analyse en cours (un disque entier peut prendre plusieurs minutes)…</span></div>
    <template v-if="report">
      <p class="hint-note">{{ report.files_scanned.toLocaleString("fr-FR") }} fichiers analysés</p>
      <strong>Dossiers</strong>
      <div v-for="f in report.folders" :key="f.path" class="file-row-simple">
        <span class="file-name">{{ f.path }}</span><span class="file-size">{{ fmt(f.bytes) }}</span>
        <NButton variant="ghost" size="sm" @click="show(f.path, false)">Ouvrir</NButton>
      </div>
      <strong>Fichiers</strong>
      <div v-for="f in report.files" :key="f.path" class="file-row-simple">
        <span class="file-name">{{ f.path }}</span><span class="file-size">{{ fmt(f.bytes) }}</span>
        <NButton variant="ghost" size="sm" @click="show(f.path, true)">Ouvrir</NButton>
      </div>
    </template>
  </div>
</template>
