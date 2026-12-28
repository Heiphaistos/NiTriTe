<script setup lang="ts">
import { computed } from "vue";
import JobCard from "@/components/shared/JobCard.vue";
import { useJobsStore } from "@/stores/jobs";

/**
 * Affiche dans la page l'opération en cours (ou la dernière terminée) d'une
 * famille : même état et mêmes boutons que la fenêtre de suivi.
 */
const props = defineProps<{ kind: string }>();
const store = useJobsStore();
const job = computed(() => store.latestOfKind(props.kind));
</script>

<template>
  <JobCard v-if="job" :job="job" />
</template>
