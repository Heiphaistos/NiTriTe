<script setup lang="ts">
/**
 * Encart d'information uniforme (icône + message), décliné par gravité.
 * Remplace les bannières ad hoc des pages pour un style cohérent partout.
 */
import { computed } from "vue";
import { Info, AlertTriangle, AlertOctagon, CheckCircle2 } from "lucide-vue-next";

const props = withDefaults(defineProps<{
  tone?: "info" | "warning" | "danger" | "success";
  /** Aligner l'icône en haut (messages sur plusieurs lignes). */
  top?: boolean;
}>(), { tone: "info", top: false });

const icon = computed(() => ({ info: Info, warning: AlertTriangle, danger: AlertOctagon, success: CheckCircle2 }[props.tone]));
</script>

<template>
  <div class="n-notice" :class="[`n-notice--${tone}`, { 'n-notice--top': top }]" role="note">
    <component :is="icon" :size="15" class="n-notice-icon" />
    <div class="n-notice-body"><slot /></div>
  </div>
</template>

<style scoped>
.n-notice {
  display: flex; gap: 10px; align-items: center;
  padding: 10px 14px; border-radius: var(--radius-md);
  font-size: 12.5px; line-height: 1.45; border: 1px solid transparent;
}
.n-notice--top { align-items: flex-start; }
.n-notice-icon { flex-shrink: 0; }
.n-notice--top .n-notice-icon { margin-top: 1px; }
.n-notice-body { min-width: 0; }
.n-notice--info    { background: var(--info-muted);    color: var(--info);    border-color: color-mix(in srgb, var(--info) 30%, transparent); }
.n-notice--warning { background: var(--warning-muted); color: var(--warning); border-color: color-mix(in srgb, var(--warning) 30%, transparent); }
.n-notice--danger  { background: var(--danger-muted);  color: var(--danger);  border-color: color-mix(in srgb, var(--danger) 30%, transparent); }
.n-notice--success { background: var(--success-muted); color: var(--success); border-color: color-mix(in srgb, var(--success) 30%, transparent); }
</style>
