<script setup lang="ts">
import { ref } from "vue";
import { invokeRaw } from "@/utils/invoke";
import { Wrench } from "lucide-vue-next";
import NButton from "@/components/ui/NButton.vue";
import { useNotificationStore } from "@/stores/notifications";

interface Fix { fixed: number; details: string[] }
const notify = useNotificationStore();
const ext = ref("all");
const busy = ref(false);
const details = ref<string[]>([]);

async function run(cmd: string, args: Record<string, unknown>, label: string) {
  busy.value = true; details.value = [];
  try {
    const r = await invokeRaw<Fix>(cmd, args);
    details.value = r.details;
    notify.success(label, r.fixed ? `${r.fixed} entrée(s) corrigée(s)` : "Rien à corriger");
  } catch (e) { notify.error(label, String(e).slice(0, 160)); }
  busy.value = false;
}
</script>

<template>
  <div>
    <div class="info-banner"><Wrench :size="14" /><div><strong>Réparation d'extensions et d'outils</strong> — Corrige les associations .exe .com .bat .cmd .msi .reg .vbs détournées par un malware et réactive regedit, le gestionnaire des tâches, l'invite de commandes, msconfig et la restauration système. Nitrite doit tourner en administrateur.</div></div>
    <div class="toolbar">
      <select v-model="ext" class="drive-select-sm" :disabled="busy">
        <option value="all">Toutes</option><option v-for="e in ['.exe', '.com', '.bat', '.cmd', '.msi', '.reg', '.vbs']" :key="e" :value="e">{{ e }}</option>
      </select>
      <NButton variant="primary" size="sm" :loading="busy" @click="run('fix_file_association', { ext }, 'Associations')">Réparer les associations</NButton>
      <NButton variant="ghost" size="sm" :loading="busy" @click="run('unlock_windows_tools', {}, 'Outils Windows')">Réactiver les outils bloqués</NButton>
    </div>
    <div v-for="(d, i) in details" :key="i" class="hint-note">{{ d }}</div>
  </div>
</template>
