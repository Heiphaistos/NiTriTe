<script setup lang="ts">
import { ref, computed, onMounted, onBeforeUnmount } from "vue";
import { invoke, invokeRaw } from "@/utils/invoke";
import { listen } from "@tauri-apps/api/event";
import { UserCog, RefreshCw, RotateCcw } from "lucide-vue-next";
import NButton from "@/components/ui/NButton.vue";
import NSpinner from "@/components/ui/NSpinner.vue";
import { useNotificationStore } from "@/stores/notifications";

interface Profile { sid: string; name: string; path: string; dir_exists: boolean; loaded: boolean; is_current: boolean; state: number; has_bak_key: boolean; }
interface Report { id: string; sid: string; old_dir_backup: string; new_dir: string; reg_backup: string; copied_ok: boolean; robocopy_code: number; log: string[]; }

const notify = useNotificationStore();
const profiles = ref<Profile[]>([]);
const reports = ref<Report[]>([]);
const selected = ref("");
const keepPackages = ref(false);
const keepWindows = ref(false);
const confirmed = ref(false);
const loading = ref(false);
const busy = ref(false);
const progress = ref<string[]>([]);
let unlisten: (() => void) | null = null;

const current = computed(() => profiles.value.find((p) => p.sid === selected.value));
const blocker = computed(() => {
  const p = current.value;
  if (!p) return "Choisir un compte";
  if (p.loaded) return "Session ouverte : déconnecter ce compte d'abord";
  if (p.is_current) return "Profil de la session courante : se connecter avec un autre compte administrateur";
  if (!p.dir_exists) return "Dossier de profil absent";
  return "";
});

const msg = (e: unknown) => (e instanceof Error ? e.message : String(e)).slice(0, 200);

async function load() {
  loading.value = true;
  try {
    profiles.value = await invoke<Profile[]>("list_windows_profiles");
    reports.value = await invoke<Report[]>("list_profile_fix_reports");
  } catch (e) { notify.error("Profils Windows", msg(e)); }
  loading.value = false;
}

async function repair() {
  if (blocker.value || !confirmed.value) return;
  busy.value = true; progress.value = [];
  try {
    const r = await invokeRaw<Report>("repair_windows_profile", {
      opts: { sid: selected.value, keep_packages: keepPackages.value, keep_windows: keepWindows.value },
    });
    r.copied_ok
      ? notify.success("Profil réparé", "Ouvrir la session du compte pour vérifier. Ancien profil conservé.")
      : notify.warning("Profil recréé, copie incomplète", `robocopy code ${r.robocopy_code}`);
  } catch (e) { notify.error("Réparation échouée", msg(e)); }
  confirmed.value = false; busy.value = false;
  await load();
}

async function rollback(r: Report) {
  busy.value = true;
  try { notify.success("Retour arrière", await invokeRaw<string>("rollback_windows_profile", { id: r.id })); }
  catch (e) { notify.error("Retour arrière impossible", msg(e)); }
  busy.value = false;
  await load();
}

onMounted(async () => {
  unlisten = await listen<string>("profile-fix-progress", (ev) => progress.value.push(ev.payload));
  await load();
});
onBeforeUnmount(() => unlisten?.());
</script>

<template>
  <div>
    <div class="info-banner">
      <UserCog :size="14" />
      <div>
        <strong>Réparation de profil Windows</strong> — Corrige un profil corrompu (menu Démarrer vide, Edge ou Store en panne,
        connexion impossible) sans réinstaller Windows. Le compte, son mot de passe et son lien Microsoft sont conservés :
        l'ancien profil est mis de côté, Windows en recrée un neuf, puis les données sont recopiées.
        <br><em style="font-size:11px;opacity:.8">Lancer Nitrite en administrateur, depuis un autre compte que celui à réparer. L'ancien dossier reste disponible pour un retour arrière.</em>
      </div>
    </div>

    <div class="toolbar">
      <label class="drive-label">Compte :</label>
      <select v-model="selected" class="drive-select-sm" :disabled="busy">
        <option value="" disabled>— choisir —</option>
        <option v-for="p in profiles" :key="p.sid" :value="p.sid">
          {{ p.name }}{{ p.is_current ? " (session courante)" : "" }}{{ p.loaded ? " (ouvert)" : "" }}{{ p.state ? ` · état ${p.state}` : "" }}
        </option>
      </select>
      <NButton variant="ghost" size="sm" :loading="loading" @click="load"><RefreshCw :size="13" /> Actualiser</NButton>
    </div>

    <div v-if="current" class="options">
      <div class="hint-note">{{ current.path }}</div>
      <label><input type="checkbox" v-model="keepPackages" :disabled="busy"> Conserver les données des applis du Store (<code>AppData\Local\Packages</code>)</label>
      <label><input type="checkbox" v-model="keepWindows" :disabled="busy"> Conserver les réglages système (<code>AppData\Local\Microsoft\Windows</code>)</label>
      <label><input type="checkbox" v-model="confirmed" :disabled="busy || !!blocker"> Je confirme : le profil sera remplacé par un profil neuf (ancien dossier conservé)</label>
      <p v-if="blocker" class="hint-note">⚠ {{ blocker }}</p>
      <NButton variant="primary" size="sm" :loading="busy" :disabled="!!blocker || !confirmed" @click="repair">
        <UserCog :size="13" /> Réparer ce profil
      </NButton>
    </div>

    <div v-if="busy || progress.length" class="options">
      <div v-if="busy" class="loading-state"><NSpinner :size="16" /><span>Réparation en cours, ne pas éteindre le PC…</span></div>
      <div v-for="(l, i) in progress" :key="i" class="hint-note">{{ l }}</div>
    </div>

    <div v-if="reports.length" class="options">
      <strong>Réparations effectuées</strong>
      <div v-for="r in reports" :key="r.id" class="file-row-simple">
        <span class="file-name">{{ r.id }} — {{ r.new_dir }}</span>
        <span class="file-date">{{ r.copied_ok ? "copie OK" : `copie incomplète (${r.robocopy_code})` }}</span>
        <span class="file-source">{{ r.old_dir_backup }}</span>
        <NButton variant="ghost" size="sm" :disabled="busy" @click="rollback(r)"><RotateCcw :size="11" /> Annuler</NButton>
      </div>
    </div>
  </div>
</template>

<style scoped>
.options { display: flex; flex-direction: column; gap: 8px; margin: 12px 0; }
.options label { display: flex; gap: 8px; align-items: center; font-size: 13px; }
</style>
