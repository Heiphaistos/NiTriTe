<script setup lang="ts">
import { ref, onMounted } from "vue";
import { invokeRaw } from "@/utils/invoke";
import { RefreshCw, Download, EyeOff, Trash2 } from "lucide-vue-next";
import NButton from "@/components/ui/NButton.vue";
import NSpinner from "@/components/ui/NSpinner.vue";
import { useNotificationStore } from "@/stores/notifications";

interface Upd { id: string; title: string; kb: string; size: number; reboot: boolean; optional: boolean; uninstallable: boolean; hidden: boolean }
interface Hist { title: string; date: string; result: number }
interface State { policy_disabled: boolean; service_start: string }

const notify = useNotificationStore();
const kind = ref<"available" | "hidden" | "installed">("available");
const list = ref<Upd[]>([]);
const history = ref<Hist[]>([]);
const sel = ref<Set<string>>(new Set());
const state = ref<State | null>(null);
const busy = ref(false);
const showHistory = ref(false);

const fmt = (b: number) => (b ? (b / (1 << 20)).toFixed(1) + " Mo" : "");
const msg = (e: unknown) => String(e).slice(0, 200);

async function loadState() { try { state.value = await invokeRaw<State>("wau_state"); } catch (e) { notify.error("Windows Update", msg(e)); } }
async function search() {
  busy.value = true; list.value = []; sel.value = new Set(); showHistory.value = false;
  try { list.value = await invokeRaw<Upd[]>("wau_search", { kind: kind.value }) ?? []; }
  catch (e) { notify.error("Recherche impossible", msg(e)); }
  busy.value = false;
}
async function run(label: string, cmd: string, args: Record<string, unknown>) {
  busy.value = true;
  try { await invokeRaw(cmd, args); notify.success(label, "Terminé"); } catch (e) { notify.error(label, msg(e)); }
  busy.value = false; await search();
}
const ids = () => [...sel.value];
const toggle = (id: string) => { const s = new Set(sel.value); s.has(id) ? s.delete(id) : s.add(id); sel.value = s; };
async function loadHistory() {
  busy.value = true;
  try { history.value = await invokeRaw<Hist[]>("wau_history") ?? []; showHistory.value = true; } catch (e) { notify.error("Historique", msg(e)); }
  busy.value = false;
}
async function policy(on: boolean) { try { await invokeRaw("wau_set_policy", { disabled: on }); } catch (e) { notify.error("Stratégie", msg(e)); } await loadState(); }
async function service(mode: string) { try { await invokeRaw("wau_set_service", { mode }); } catch (e) { notify.error("Service", msg(e)); } await loadState(); }
onMounted(loadState);
</script>

<template>
  <div>
    <div class="info-banner"><Download :size="14" /><div><strong>Windows Update</strong> — Rechercher, installer, masquer, désinstaller les mises à jour et bloquer les mises à jour automatiques. Nitrite doit tourner en administrateur.</div></div>
    <div class="toolbar" v-if="state">
      <span class="count">Stratégie « pas de mise à jour automatique » : {{ state.policy_disabled ? "active" : "inactive" }}</span>
      <NButton variant="ghost" size="sm" @click="policy(!state.policy_disabled)">{{ state.policy_disabled ? "Retirer le blocage" : "Bloquer par stratégie" }}</NButton>
      <span class="count">Service : {{ state.service_start }}</span>
      <NButton variant="ghost" size="sm" @click="service('disabled')">Désactiver</NButton>
      <NButton variant="ghost" size="sm" @click="service('manual')">Manuel</NButton>
      <NButton variant="ghost" size="sm" @click="service('automatic')">Automatique</NButton>
    </div>
    <p class="hint-note">⚠ Désactiver le service arrête aussi les mises à jour automatiques des applis du Store.</p>
    <div class="toolbar">
      <select v-model="kind" class="drive-select-sm" :disabled="busy"><option value="available">À installer</option><option value="installed">Installées</option><option value="hidden">Masquées</option></select>
      <NButton variant="primary" size="sm" :loading="busy" @click="search"><RefreshCw :size="13" /> Rechercher</NButton>
      <NButton variant="ghost" size="sm" :disabled="busy" @click="loadHistory">Historique</NButton>
      <template v-if="sel.size">
        <NButton v-if="kind === 'available'" variant="primary" size="sm" :disabled="busy" @click="run('Installation', 'wau_install', { ids: ids() })"><Download :size="13" /> Installer {{ sel.size }}</NButton>
        <NButton v-if="kind !== 'installed'" variant="ghost" size="sm" :disabled="busy" @click="run(kind === 'hidden' ? 'Démasquage' : 'Masquage', 'wau_set_hidden', { ids: ids(), hidden: kind !== 'hidden' })"><EyeOff :size="13" /> {{ kind === "hidden" ? "Démasquer" : "Masquer" }}</NButton>
        <NButton v-if="kind === 'installed'" variant="ghost" size="sm" :disabled="busy" @click="run('Désinstallation', 'wau_uninstall', { ids: ids() })"><Trash2 :size="13" /> Désinstaller</NButton>
      </template>
    </div>
    <div v-if="busy" class="loading-state"><NSpinner :size="18" /><span>Interrogation de Windows Update (peut durer une minute)…</span></div>
    <label v-for="u in list" :key="u.id" class="file-row-simple" style="display:flex;gap:8px">
      <input type="checkbox" :checked="sel.has(u.id)" @change="toggle(u.id)" :disabled="kind === 'installed' && !u.uninstallable">
      <span class="file-name">{{ u.title }}</span><span class="file-size">{{ fmt(u.size) }}</span><span v-if="u.reboot" class="count">redémarrage</span>
    </label>
    <div v-if="showHistory"><div v-for="(h, i) in history" :key="i" class="file-row-simple"><span class="file-name">{{ h.title }}</span><span class="file-date">{{ h.date }}</span><span>{{ h.result === 2 ? "réussi" : h.result === 4 ? "échec" : h.result }}</span></div></div>
  </div>
</template>
