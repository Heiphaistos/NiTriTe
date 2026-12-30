<script setup lang="ts">
/**
 * En-tête unique de toutes les pages : icône, titre, sous-titre, actions à droite.
 * Le titre et l'icône viennent du menu (data/navigation.ts) : une page porte donc
 * toujours le même nom que l'entrée sur laquelle on a cliqué.
 */
import { computed } from "vue";
import { useRoute } from "vue-router";
import { navigationSections } from "@/data/navigation";
import { getNavIcon } from "@/data/navIcons";

const props = defineProps<{ title?: string; subtitle?: string }>();
const route = useRoute();
const item = computed(() => navigationSections.flatMap((s) => s.items).find((i) => i.route === route?.path));
const heading = computed(() => props.title ?? item.value?.label ?? "");
</script>

<template>
  <header class="page-header">
    <div v-if="item" class="page-header-icon" aria-hidden="true"><component :is="getNavIcon(item.icon)" :size="20" /></div>
    <div class="page-header-text">
      <h1>{{ heading }}</h1>
      <p v-if="$slots.subtitle || subtitle" class="page-subtitle"><slot name="subtitle">{{ subtitle }}</slot></p>
    </div>
    <div v-if="$slots.default" class="page-header-actions"><slot /></div>
  </header>
</template>

<style scoped>
.page-header { display: flex; align-items: center; flex-wrap: wrap; gap: 12px; }
.page-header-icon {
  display: flex; align-items: center; justify-content: center; flex-shrink: 0;
  width: 40px; height: 40px; border-radius: var(--radius-lg);
  background: var(--accent-muted); color: var(--accent-primary);
}
.page-header-text { flex: 1 1 260px; min-width: 0; }
.page-header h1 { font-size: 22px; font-weight: 700; line-height: 1.25; margin: 0; }
.page-subtitle { margin: 2px 0 0; }
.page-header-actions { display: flex; flex-wrap: wrap; align-items: center; justify-content: flex-end; gap: 8px; max-width: 100%; }
</style>
