<script setup lang="ts">
import { ref, onMounted } from "vue";
import { invoke, invokeRaw, isTauriContext } from "@/utils/invoke";
import { Search, Database } from "lucide-vue-next";
import NSpinner from "@/components/ui/NSpinner.vue";
import NButton from "@/components/ui/NButton.vue";
import { useNotificationStore } from "@/stores/notifications";

const notify = useNotificationStore();

interface RecoveredFile { name: string; path: string; size_bytes: number; deleted_date: string; source: string; is_dir: boolean; }

const mftFiles = ref<RecoveredFile[]>([]);
const loadingMft = ref(false);
const mftDrive = ref("C");
const ntfsDrives = ref<string[]>([]);
const hasScanned = ref(false);

async function loadDrives() {
  try { ntfsDrives.value = await invoke<string[]>("get_ntfs_drives"); }
  catch (e: unknown) {
    if (isTauriContext()) notify.warning("Lecteurs NTFS", (e instanceof Error ? e.message : String(e)).slice(0, 120));
  }
}

async function scanMft() {
  loadingMft.value = true; mftFiles.value = [];
  try {
    mftFiles.value = await invokeRaw<RecoveredFile[]>("scan_deleted_files", { drive: mftDrive.value });
  } catch (e: unknown) { notify.error("Lecture du journal impossible", (e instanceof Error ? e.message : String(e)).slice(0, 300)); }
  loadingMft.value = false; hasScanned.value = true;
}

async function scanAllMft() {
  loadingMft.value = true; mftFiles.value = [];
  try {
    mftFiles.value = await invokeRaw<RecoveredFile[]>("scan_all_deleted_files");
  } catch (e: unknown) { notify.error("Lecture des journaux impossible", (e instanceof Error ? e.message : String(e)).slice(0, 300)); }
  loadingMft.value = false; hasScanned.value = true;
}

/** Dossier d'origine : le chemin sans le nom. Seul le lecteur est connu si le dossier a disparu aussi. */
function originOf(f: RecoveredFile): string {
  const cut = f.path.lastIndexOf("\\");
  return cut > 2 ? f.path.slice(0, cut) : `${f.path} (dossier d'origine supprimé lui aussi)`;
}

function formatDate(raw: string) {
  if (!raw) return "—";
  try { return new Date(raw).toLocaleString("fr-FR"); } catch { return raw; }
}

onMounted(loadDrives);
</script>

<template>
  <div>
    <div class="info-banner">
      <Search :size="14" />
      <div>
        <strong>Journal NTFS (USN)</strong> — NTFS enregistre chaque suppression dans un journal interne.
        Cet outil le lit directement et donne, pour chaque fichier supprimé, son nom, son dossier d'origine et la date exacte de suppression.
        <br><em style="font-size:11px;opacity:.8">Le journal ne contient ni le contenu ni la taille des fichiers. Il sert à savoir quoi chercher : pour récupérer le contenu, utilisez les clichés (onglet Versions précédentes), la corbeille, ou un outil comme Recuva ou TestDisk. Sur un SSD, le contenu d'un fichier supprimé est le plus souvent effacé définitivement (TRIM).</em>
      </div>
    </div>

    <div class="toolbar">
      <label class="drive-label">Lecteur :</label>
      <select v-model="mftDrive" class="drive-select-sm">
        <option v-for="d in (ntfsDrives.length ? ntfsDrives.map(x => x.replace(':','')) : ['C','D','E','F','G'])" :key="d" :value="d">{{ d }}:</option>
      </select>
      <NButton variant="primary" size="sm" :loading="loadingMft" @click="scanMft">
        <Search :size="13" /> Scanner
      </NButton>
      <NButton variant="ghost" size="sm" :loading="loadingMft" @click="scanAllMft">
        <Database :size="13" /> Tous les lecteurs NTFS
      </NButton>
      <span class="count">{{ mftFiles.length }} entrée(s)</span>
    </div>

    <div v-if="loadingMft" class="loading-state"><NSpinner :size="20" /><span>Lecture du journal NTFS...</span></div>
    <div v-else-if="mftFiles.length === 0" class="empty">
      <Database :size="28" />
      <!-- Sans hasScanned, ce même message "Lancez le scan" restait affiché même
           après un scan réellement effectué n'ayant rien trouvé (journal USN sans
           suppression récente, ou désactivé) — laissant croire à l'utilisateur
           qu'il n'a encore rien lancé alors qu'un scan complet vient d'avoir lieu. -->
      <p>{{ hasScanned ? 'Aucune suppression récente trouvée dans le journal NTFS.' : 'Lancez le scan pour voir les suppressions récentes' }}</p>
    </div>
    <div v-else class="files-table files-table-mft">
      <div class="file-row-mft header-row">
        <span>Nom</span><span>Dossier d'origine</span><span>Supprimé le</span>
      </div>
      <div v-for="(f, i) in mftFiles" :key="i" class="file-row-mft">
        <span class="file-name" :title="f.name">{{ f.is_dir ? "📁 " : "" }}{{ f.name }}</span>
        <span class="file-origin" :title="originOf(f)">{{ originOf(f) }}</span>
        <span class="file-date">{{ formatDate(f.deleted_date) }}</span>
      </div>
    </div>
    <p class="hint-note">Pour récupérer ces fichiers : clichés (Versions précédentes), corbeille, ou Recuva / TestDisk (disponibles dans l'installeur).</p>
  </div>
</template>

<!-- Mêmes règles que la page : un style « scoped » de la page ne descend pas
     dans ses composants enfants, ces onglets s'affichaient donc sans mise en forme. -->
<style scoped src="../../pages/DataRecoveryPage.css"></style>
