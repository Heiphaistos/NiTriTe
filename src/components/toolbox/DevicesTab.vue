<script setup lang="ts">
import { ref, computed, onMounted } from "vue";
import { invokeRaw } from "@/utils/invoke";
import { open as pickDir } from "@tauri-apps/plugin-dialog";
import { Cpu, RefreshCw, Save } from "lucide-vue-next";
import NButton from "@/components/ui/NButton.vue";
import NSpinner from "@/components/ui/NSpinner.vue";
import { useNotificationStore } from "@/stores/notifications";

interface Dev { id: string; name: string | null; class: string | null; manufacturer: string | null; status: string; problem: number; present: boolean }
interface Res { ok: string[]; failed: string[] }

const notify = useNotificationStore();
const devs = ref<Dev[]>([]);
const sel = ref<Set<string>>(new Set());
const absent = ref(false);
const filter = ref("");
const busy = ref(false);
const shown = computed(() => devs.value.filter((d) => !filter.value || `${d.name} ${d.class} ${d.id}`.toLowerCase().includes(filter.value.toLowerCase())));
const msg = (e: unknown) => String(e).slice(0, 200);

async function load() {
  busy.value = true; sel.value = new Set();
  try { devs.value = (await invokeRaw<Dev[]>("dev_list", { includeAbsent: absent.value })) ?? []; } catch (e) { notify.error("Périphériques", msg(e)); }
  busy.value = false;
}
const toggle = (id: string) => { const s = new Set(sel.value); s.has(id) ? s.delete(id) : s.add(id); sel.value = s; };
async function act(action: string, label: string) {
  if (action === "remove" && !confirm(`Désinstaller ${sel.value.size} périphérique(s) ? Windows les réinstallera au prochain scan si le matériel est présent.`)) return;
  busy.value = true;
  try { const r = await invokeRaw<Res>("dev_action", { action, ids: [...sel.value] }); r.failed.length ? notify.warning(label, `${r.ok.length} réussi(s), ${r.failed.length} échec(s)`) : notify.success(label, `${r.ok.length} périphérique(s)`); }
  catch (e) { notify.error(label, msg(e)); }
  busy.value = false; await load();
}
async function rescan() { busy.value = true; try { await invokeRaw("dev_rescan"); notify.success("Détection", "Terminée"); } catch (e) { notify.error("Détection", msg(e)); } busy.value = false; await load(); }
async function exportDrivers() {
  const d = await pickDir({ directory: true }); if (typeof d !== "string") return;
  busy.value = true;
  try { notify.success("Pilotes sauvegardés", await invokeRaw<string>("dev_export_drivers", { dir: d })); } catch (e) { notify.error("Sauvegarde des pilotes", msg(e)); }
  busy.value = false;
}
onMounted(load);
</script>

<template>
  <div>
    <div class="info-banner"><Cpu :size="14" /><div><strong>Périphériques</strong> — Activer, désactiver, redémarrer ou désinstaller des périphériques en lot, détecter le nouveau matériel, sauvegarder tous les pilotes tiers. Nitrite doit tourner en administrateur.</div></div>
    <div class="toolbar">
      <input v-model="filter" placeholder="Filtrer…" class="drive-select-sm">
      <label style="font-size:13px"><input type="checkbox" v-model="absent" @change="load"> Afficher les absents</label>
      <NButton variant="ghost" size="sm" :disabled="busy" @click="load"><RefreshCw :size="13" /> Actualiser</NButton>
      <NButton variant="ghost" size="sm" :disabled="busy" @click="rescan">Détecter le matériel</NButton>
      <NButton variant="ghost" size="sm" :disabled="busy" @click="exportDrivers"><Save :size="13" /> Sauvegarder les pilotes</NButton>
    </div>
    <div class="toolbar" v-if="sel.size">
      <span class="count">{{ sel.size }} sélectionné(s)</span>
      <NButton variant="primary" size="sm" :disabled="busy" @click="act('enable', 'Activation')">Activer</NButton>
      <NButton variant="ghost" size="sm" :disabled="busy" @click="act('disable', 'Désactivation')">Désactiver</NButton>
      <NButton variant="ghost" size="sm" :disabled="busy" @click="act('restart', 'Redémarrage')">Redémarrer</NButton>
      <NButton variant="ghost" size="sm" :disabled="busy" @click="act('remove', 'Désinstallation')">Désinstaller</NButton>
    </div>
    <div v-if="busy" class="loading-state"><NSpinner :size="18" /><span>Travail en cours…</span></div>
    <label v-for="d in shown" :key="d.id" class="file-row-simple" style="display:flex;gap:8px">
      <input type="checkbox" :checked="sel.has(d.id)" @change="toggle(d.id)">
      <span class="file-name">{{ d.name || d.id }}</span><span class="count">{{ d.class }}</span>
      <span class="count" :style="d.problem ? 'color:#e5484d' : ''">{{ d.problem ? `erreur ${d.problem}` : d.present ? d.status : "absent" }}</span>
    </label>
  </div>
</template>
