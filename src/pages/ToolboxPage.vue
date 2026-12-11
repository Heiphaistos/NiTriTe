<script setup lang="ts">
defineOptions({ name: "ToolboxPage" });
import { ref } from "vue";
import { HardDrive, Copy, Wrench } from "lucide-vue-next";
import HeavyFoldersTab from "@/components/toolbox/HeavyFoldersTab.vue";
import DuplicatesTab from "@/components/toolbox/DuplicatesTab.vue";
import ExtensionsTab from "@/components/toolbox/ExtensionsTab.vue";

type Tab = "heavy" | "dups" | "ext";
const tab = ref<Tab>("heavy");
</script>

<template>
  <div class="page-container">
    <div class="tabs">
      <button class="tab-btn" :class="{ active: tab === 'heavy' }" @click="tab = 'heavy'"><HardDrive :size="14" /> Gros dossiers</button>
      <button class="tab-btn" :class="{ active: tab === 'dups' }" @click="tab = 'dups'"><Copy :size="14" /> Doublons</button>
      <button class="tab-btn" :class="{ active: tab === 'ext' }" @click="tab = 'ext'"><Wrench :size="14" /> Extensions & outils</button>
    </div>
    <div class="tab-content">
      <HeavyFoldersTab v-if="tab === 'heavy'" />
      <DuplicatesTab v-if="tab === 'dups'" />
      <ExtensionsTab v-if="tab === 'ext'" />
    </div>
  </div>
</template>
