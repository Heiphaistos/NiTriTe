<script setup lang="ts">
import { ref, computed } from "vue";
import { invokeRaw } from "@/utils/invoke";
import { open as pickDir } from "@tauri-apps/plugin-dialog";
import { Copy, FolderOpen, Trash2 } from "lucide-vue-next";
import NButton from "@/components/ui/NButton.vue";
import NSpinner from "@/components/ui/NSpinner.vue";
import { useNotificationStore } from "@/stores/notifications";

interface DupFile { path: string; modified: number }
interface Group { size: number; files: DupFile[] }
interface DelResult { deleted: string[]; failed: string[] }

const PRESETS: Record<string, string[]> = {
  all: [], pictures: ["jpg", "jpeg", "png", "gif", "bmp", "tif", "tiff", "webp"],
  videos: ["mp4", "mkv", "avi", "mov", "wmv"], music: ["mp3", "flac", "wav", "ogg", "m4a"], docs: ["pdf", "doc", "docx", "xls", "xlsx", "txt", "odt"],
};
const notify = useNotificationStore();
const folders = ref<string[]>([]);
const recursive = ref(true);
const preset = ref("all");
const sameName = ref(false);
const content = ref<"none" | "partial" | "full">("full");
const recycle = ref(true);
const busy = ref(false);
const groups = ref<Group[]>([]);
const marked = ref<Set<string>>(new Set());

const markedCount = computed(() => marked.value.size);
const fmt = (b: number) => (b >= 1 << 30 ? (b / (1 << 30)).toFixed(2) + " Go" : b >= 1 << 20 ? (b / (1 << 20)).toFixed(1) + " Mo" : (b / 1024).toFixed(1) + " Ko");

async function add() { const d = await pickDir({ directory: true }); if (typeof d === "string" && !folders.value.includes(d)) folders.value.push(d); }
async function scan() {
  if (!folders.value.length) return notify.warning("Doublons", "Ajouter au moins un dossier");
  busy.value = true; groups.value = []; marked.value = new Set();
  try {
    groups.value = await invokeRaw<Group[]>("find_duplicate_files", { opts: { folders: folders.value, recursive: recursive.value, extensions: PRESETS[preset.value], same_name: sameName.value, content: content.value, include_empty: false } });
    if (!groups.value.length) notify.info("Doublons", "Aucun doublon trouvé");
  } catch (e) { notify.error("Recherche impossible", String(e).slice(0, 160)); }
  busy.value = false;
}
function toggle(p: string) { const s = new Set(marked.value); s.has(p) ? s.delete(p) : s.add(p); marked.value = s; }
/** Garde un seul fichier par groupe (le plus ancien) et coche les autres. */
function keepOldest() {
  const s = new Set<string>();
  for (const g of groups.value) [...g.files].sort((a, b) => a.modified - b.modified).slice(1).forEach((f) => s.add(f.path));
  marked.value = s;
}
async function remove() {
  busy.value = true;
  try {
    const r = await invokeRaw<DelResult>("delete_duplicate_files", { paths: [...marked.value], recycle: recycle.value });
    const gone = new Set(r.deleted);
    groups.value = groups.value.map((g) => ({ ...g, files: g.files.filter((f) => !gone.has(f.path)) })).filter((g) => g.files.length > 1);
    marked.value = new Set(r.failed);
    r.failed.length ? notify.warning("Suppression partielle", `${r.deleted.length} supprimés, ${r.failed.length} échecs`) : notify.success("Doublons supprimés", `${r.deleted.length} fichier(s)`);
  } catch (e) { notify.error("Suppression impossible", String(e).slice(0, 160)); }
  busy.value = false;
}
</script>

<template>
  <div>
    <div class="info-banner"><Copy :size="14" /><div><strong>Doublons</strong> — Compare la taille, éventuellement le nom, puis le contenu. Coche ce que tu veux supprimer ; rien n'est supprimé sans clic.</div></div>
    <div class="toolbar">
      <NButton variant="ghost" size="sm" :disabled="busy" @click="add"><FolderOpen :size="13" /> Ajouter un dossier</NButton>
      <span v-for="f in folders" :key="f" class="count">{{ f }} <a href="#" @click.prevent="folders = folders.filter((x) => x !== f)">✕</a></span>
    </div>
    <div class="toolbar">
      <label style="font-size:13px"><input type="checkbox" v-model="recursive"> Sous-dossiers</label>
      <select v-model="preset" class="drive-select-sm"><option value="all">Tous les fichiers</option><option value="pictures">Images</option><option value="videos">Vidéos</option><option value="music">Musique</option><option value="docs">Documents</option></select>
      <select v-model="content" class="drive-select-sm"><option value="none">Taille seule</option><option value="partial">Contenu partiel (2 Mo début/fin)</option><option value="full">Contenu complet</option></select>
      <label style="font-size:13px"><input type="checkbox" v-model="sameName"> Même nom exigé</label>
      <NButton variant="primary" size="sm" :loading="busy" @click="scan">Rechercher</NButton>
    </div>
    <div v-if="busy" class="loading-state"><NSpinner :size="18" /><span>Travail en cours…</span></div>
    <template v-if="groups.length">
      <div class="toolbar">
        <NButton variant="ghost" size="sm" @click="keepOldest">Garder le plus ancien</NButton>
        <NButton variant="ghost" size="sm" @click="marked = new Set()">Tout décocher</NButton>
        <label style="font-size:13px"><input type="checkbox" v-model="recycle"> Envoyer à la corbeille</label>
        <NButton variant="primary" size="sm" :disabled="!markedCount || busy" @click="remove"><Trash2 :size="13" /> Supprimer {{ markedCount }} fichier(s)</NButton>
      </div>
      <div v-for="(g, i) in groups" :key="i" style="margin:10px 0">
        <strong>{{ fmt(g.size) }} × {{ g.files.length }}</strong>
        <label v-for="f in g.files" :key="f.path" class="file-row-simple" style="display:flex;gap:8px"><input type="checkbox" :checked="marked.has(f.path)" @change="toggle(f.path)"><span class="file-name">{{ f.path }}</span></label>
      </div>
    </template>
  </div>
</template>
