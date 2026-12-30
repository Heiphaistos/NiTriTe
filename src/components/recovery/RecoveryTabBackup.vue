<script setup lang="ts">
import { ref, computed, onMounted } from "vue";
import { invoke, invokeRaw } from "@/utils/invoke";
import { RefreshCw, CheckSquare, Square, Folder, FolderOpen, Save, CheckCircle, XCircle, Plus } from "lucide-vue-next";
import NButton from "@/components/ui/NButton.vue";
import JobInline from "@/components/shared/JobInline.vue";
import NSpinner from "@/components/ui/NSpinner.vue";
import { useNotificationStore } from "@/stores/notifications";

const notify = useNotificationStore();

interface UserFolder {
  name: string; path: string; size_mb: number; shadow_relative: string;
  profile: string; is_current_profile: boolean; file_count: number;
}
interface BackupResult {
  success: boolean; message: string; duration_secs: number; folders_count: number;
  cancelled: boolean; details: string[];
}

const userFolders = ref<UserFolder[]>([]);
const loadingFolders = ref(false);
const selectedFolders = ref<Set<string>>(new Set());
const backupTarget = ref("");
const backingUp = ref(false);
const backupResult = ref<BackupResult | null>(null);
const customFolder = ref("");

async function loadUserFolders(force = false) {
  if (!force && userFolders.value.length > 0) return;
  loadingFolders.value = true;
  try {
    // invokeRaw : mesurer un gros profil dépasse le délai de 30 s d'invoke().
    userFolders.value = await invokeRaw<UserFolder[]>("get_user_profile_folders");
    if (force || selectedFolders.value.size === 0) {
      // Un seul profil : Documents et Bureau cochés d'office. Plusieurs
      // profils : rien n'est coché, le technicien choisit le bon compte.
      const real = new Set(userFolders.value.filter(f => f.profile !== "Public").map(f => f.profile));
      selectedFolders.value = real.size === 1
        ? new Set(userFolders.value.filter(f => f.profile !== "Public" && ["Documents", "Bureau"].includes(f.name)).map(f => f.path))
        : new Set();
    }
  } catch (e: unknown) { notify.error("Erreur profil", String(e)); }
  loadingFolders.value = false;
}

/** Dossiers regroupés par profil Windows, dans l'ordre reçu. */
const folderGroups = computed(() => {
  const groups: { profile: string; current: boolean; folders: UserFolder[] }[] = [];
  for (const f of userFolders.value) {
    let g = groups.find(x => x.profile === f.profile);
    if (!g) { g = { profile: f.profile, current: f.is_current_profile, folders: [] }; groups.push(g); }
    g.folders.push(f);
  }
  return groups;
});
const selectedSizeMb = computed(() =>
  userFolders.value.filter(f => selectedFolders.value.has(f.path)).reduce((n, f) => n + f.size_mb, 0)
);

function toggleFolder(path: string) {
  if (selectedFolders.value.has(path)) selectedFolders.value.delete(path);
  else selectedFolders.value.add(path);
  selectedFolders.value = new Set(selectedFolders.value);
}

async function pickBackupTarget() {
  const { open } = await import("@tauri-apps/plugin-dialog");
  const dir = await open({ directory: true, multiple: false, title: "Choisir le dossier de destination" });
  if (dir) backupTarget.value = dir as string;
}

async function pickCustomFolder() {
  const { open } = await import("@tauri-apps/plugin-dialog");
  const dir = await open({ directory: true, multiple: false, title: "Ajouter un dossier personnalisé" });
  if (dir) customFolder.value = dir as string;
}

function addCustomFolder() {
  const f = customFolder.value.trim();
  if (!f) return;
  if (!userFolders.value.some(x => x.path === f)) {
    userFolders.value = [...userFolders.value, {
      name: f.split(/[\\/]/).pop() || f, path: f, size_mb: 0, shadow_relative: "",
      profile: "Dossiers ajoutés", is_current_profile: false, file_count: 0,
    }];
  }
  selectedFolders.value.add(f);
  selectedFolders.value = new Set(selectedFolders.value);
  customFolder.value = "";
}

async function startProfileBackup() {
  if (!backupTarget.value.trim() || selectedFolders.value.size === 0 || backingUp.value) return;
  backingUp.value = true;
  backupResult.value = null;
  // Progression, pause et arrêt : opération suivie (JobInline dans le gabarit).
  try {
    backupResult.value = await invokeRaw<BackupResult>("backup_user_folders", {
      folders: Array.from(selectedFolders.value),
      target: backupTarget.value.trim(),
    });
    const r = backupResult.value;
    if (r.cancelled) notify.warning("Sauvegarde arrêtée", r.message);
    else if (r.success) notify.success("Sauvegarde terminée", r.message);
    else notify.error("Sauvegarde incomplète", r.message);
  } catch (e: unknown) { notify.error("Erreur sauvegarde", String(e)); }
  backingUp.value = false;
}

async function openFolder(path: string) {
  try { await invoke("open_in_explorer", { path }); } catch { /* ignore */ }
}

function formatSize_mb(mb: number) {
  if (mb < 1024) return `${mb} Mo`;
  return `${(mb / 1024).toFixed(1)} Go`;
}

onMounted(() => loadUserFolders());
</script>

<template>
  <div>
    <div class="info-banner">
      <Save :size="14" />
      <span>Sauvegarde les dossiers personnels (Bureau, Documents, Images…) de <strong>tous les comptes Windows</strong> de la machine vers un disque externe. Robocopy en mode sauvegarde : les fichiers des autres comptes sont lus malgré leurs droits d'accès. Chaque compte garde son propre dossier à destination.</span>
    </div>

    <div class="toolbar">
      <NButton variant="ghost" size="sm" :loading="loadingFolders" @click="loadUserFolders(true)">
        <RefreshCw :size="13" /> Actualiser les dossiers
      </NButton>
      <span class="count">{{ userFolders.length }} dossier(s) détecté(s)</span>
    </div>

    <div v-if="loadingFolders" class="loading-state"><NSpinner :size="20" /><span>Mesure des dossiers de chaque compte…</span></div>
    <div v-else class="folders-section">
      <p class="section-label">Dossiers à sauvegarder</p>
      <p v-if="folderGroups.length > 1" class="profile-hint">
        Plusieurs comptes Windows existent sur ce PC. Cochez les dossiers du compte du client :
        NiTriTe tourne en administrateur et le compte « en cours » n'est pas forcément le sien.
      </p>
      <div v-for="g in folderGroups" :key="g.profile" class="profile-group">
        <p class="profile-name">
          {{ g.profile }}
          <span v-if="g.current" class="profile-tag">compte qui exécute NiTriTe</span>
        </p>
        <div class="folders-grid">
          <div
            v-for="f in g.folders" :key="f.path"
            class="folder-card"
            :class="{ selected: selectedFolders.has(f.path) }"
            :title="f.path"
            @click="toggleFolder(f.path)"
          >
            <CheckSquare v-if="selectedFolders.has(f.path)" :size="15" class="ic-check" />
            <Square v-else :size="15" class="ic-uncheck" />
            <Folder :size="20" class="folder-icon" />
            <div class="folder-info">
              <span class="folder-name">{{ f.name }}</span>
              <span class="folder-size">{{ f.file_count > 0 || f.size_mb > 0 ? `${formatSize_mb(f.size_mb)} · ${f.file_count.toLocaleString("fr-FR")} fichier(s)` : (f.profile === "Dossiers ajoutés" ? "taille mesurée au lancement" : "vide") }}</span>
            </div>
          </div>
        </div>
      </div>

      <div class="custom-folder-row">
        <input v-model="customFolder" class="target-input-lg" placeholder="Ajouter un dossier personnalisé..." @keydown.enter="addCustomFolder" />
        <NButton variant="ghost" size="sm" @click="pickCustomFolder"><FolderOpen :size="13" /></NButton>
        <NButton variant="ghost" size="sm" :disabled="!customFolder.trim()" @click="addCustomFolder"><Plus :size="13" /> Ajouter</NButton>
      </div>

      <p class="section-label">Destination</p>
      <div class="target-row">
        <input v-model="backupTarget" class="target-input-lg" placeholder="Chemin de destination (ex: D:\Sauvegardes\Profil)" />
        <NButton variant="ghost" size="sm" @click="pickBackupTarget">
          <FolderOpen :size="13" /> Parcourir
        </NButton>
      </div>

      <!-- Progression réelle : pourcentage, débit, temps restant, pause / reprise / arrêt -->
      <JobInline kind="backup" />

      <div v-if="backupResult" class="result-card" :class="backupResult.success ? 'success' : 'error'">
        <CheckCircle v-if="backupResult.success" :size="18" />
        <XCircle v-else :size="18" />
        <div style="min-width:0">
          <p class="result-title">{{ backupResult.success ? 'Sauvegarde terminée' : backupResult.cancelled ? 'Sauvegarde arrêtée' : 'Sauvegarde incomplète' }}</p>
          <p class="result-msg">{{ backupResult.message }}</p>
          <p class="result-meta">{{ backupResult.folders_count }} dossier(s) · {{ Math.floor(backupResult.duration_secs / 60) }} min {{ backupResult.duration_secs % 60 }} s</p>
        </div>
      </div>

      <div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap">
        <NButton
          variant="primary"
          :disabled="!backupTarget.trim() || selectedFolders.size === 0 || backingUp"
          :loading="backingUp"
          @click="startProfileBackup"
        >
          <Save :size="14" /> Lancer la sauvegarde ({{ selectedFolders.size }} dossier(s){{ selectedSizeMb > 0 ? ` · ${formatSize_mb(selectedSizeMb)}` : "" }})
        </NButton>
        <NButton v-if="backupResult?.success && backupTarget" variant="ghost" size="sm" @click="openFolder(backupTarget)">
          <FolderOpen :size="13" /> Ouvrir destination
        </NButton>
      </div>
    </div>
  </div>
</template>

<!-- Mêmes règles que la page : un style « scoped » de la page ne descend pas
     dans ses composants enfants, ces onglets s'affichaient donc sans mise en forme. -->
<style scoped src="../../pages/DataRecoveryPage.css"></style>
