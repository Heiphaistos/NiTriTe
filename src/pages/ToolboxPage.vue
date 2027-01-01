<script setup lang="ts">
defineOptions({ name: "ToolboxPage" });
import { ref } from "vue";
import { HardDrive, Copy, Wrench, Users, Download, Cpu } from "lucide-vue-next";
import HeavyFoldersTab from "@/components/toolbox/HeavyFoldersTab.vue";
import DuplicatesTab from "@/components/toolbox/DuplicatesTab.vue";
import UpdatesTab from "@/components/toolbox/UpdatesTab.vue";
import DevicesTab from "@/components/toolbox/DevicesTab.vue";
import UsersTab from "@/components/toolbox/UsersTab.vue";
import ExtensionsTab from "@/components/toolbox/ExtensionsTab.vue";

type Tab = "heavy" | "dups" | "ext" | "users" | "updates" | "devices";
const tab = ref<Tab>("heavy");
</script>

<template>
  <div class="page-container">
    <div class="tabs">
      <button class="tab-btn" :class="{ active: tab === 'heavy' }" @click="tab = 'heavy'"><HardDrive :size="14" /> Gros dossiers</button>
      <button class="tab-btn" :class="{ active: tab === 'dups' }" @click="tab = 'dups'"><Copy :size="14" /> Doublons</button>
      <button class="tab-btn" :class="{ active: tab === 'ext' }" @click="tab = 'ext'"><Wrench :size="14" /> Extensions & outils</button>
      <button class="tab-btn" :class="{ active: tab === 'users' }" @click="tab = 'users'"><Users :size="14" /> Comptes</button>
      <button class="tab-btn" :class="{ active: tab === 'updates' }" @click="tab = 'updates'"><Download :size="14" /> Windows Update</button>
      <button class="tab-btn" :class="{ active: tab === 'devices' }" @click="tab = 'devices'"><Cpu :size="14" /> Périphériques</button>
    </div>
    <div class="tab-content">
      <HeavyFoldersTab v-if="tab === 'heavy'" />
      <DuplicatesTab v-if="tab === 'dups'" />
      <ExtensionsTab v-if="tab === 'ext'" />
      <UsersTab v-if="tab === 'users'" />
      <UpdatesTab v-if="tab === 'updates'" />
      <DevicesTab v-if="tab === 'devices'" />
    </div>
  </div>
</template>
