<script setup lang="ts">
/**
 * Réglages Windows réversibles (debloat, confidentialité, performances…).
 * Moteur et catalogue repris de ForgeOpti. Les interrupteurs ne changent rien
 * tout de suite : ils préparent une sélection, relue avant application.
 */
import { computed, onMounted, reactive, ref } from "vue";
import { invoke, isTauriContext } from "@/utils/invoke";
import NCard from "@/components/ui/NCard.vue";
import NButton from "@/components/ui/NButton.vue";
import NBadge from "@/components/ui/NBadge.vue";
import NModal from "@/components/ui/NModal.vue";
import NToggle from "@/components/ui/NToggle.vue";
import NSpinner from "@/components/ui/NSpinner.vue";
import JobInline from "@/components/shared/JobInline.vue";
import { useNotificationStore } from "@/stores/notifications";
import { AlertTriangle, CheckCircle, ChevronDown, ChevronRight, RefreshCw, RotateCcw, Search, Shield, XCircle } from "lucide-vue-next";
import {
  addPreset, filterTweaks, groupTweaks, isRestorePointError, restorePointDetail, runSummary, splitPending, wanted,
  RISK_HINT, RISK_LABEL, RISK_VARIANT,
  type StateFilter, type TweakPreview, type TweakRisk, type TweakView, type TweaksOverview, type TweaksRun,
} from "@/utils/tweaksFormat";

const notify = useNotificationStore();

const overview = ref<TweaksOverview | null>(null);
const loading = ref(false);
const loadError = ref("");
const pending = ref<Set<string>>(new Set());
const open = reactive<Record<string, boolean>>({});

const search = ref("");
const category = ref("");
const risks = ref<TweakRisk[]>([]);
const stateFilter = ref<StateFilter>("all");

const all = computed<TweakView[]>(() => overview.value?.tweaks ?? []);
const categories = computed(() => [...new Set(all.value.map((t) => t.category))].sort((a, b) => a.localeCompare(b, "fr")));
const filtered = computed(() => filterTweaks(all.value, { search: search.value, category: category.value, risks: risks.value, state: stateFilter.value }, pending.value));
const groups = computed(() => groupTweaks(filtered.value));
const split = computed(() => splitPending(all.value, pending.value));
const appliedCount = computed(() => all.value.filter((t) => t.applied).length);
/** Une recherche ou un filtre actif déplie tout : on veut voir les résultats. */
const filtering = computed(() => search.value.trim() !== "" || category.value !== "" || risks.value.length > 0 || stateFilter.value !== "all");

function isOpen(cat: string): boolean {
  return filtering.value || open[cat] === true;
}

async function load() {
  loading.value = true;
  loadError.value = "";
  try {
    overview.value = await invoke<TweaksOverview>("tweaks_list");
    // Ne garder en sélection que des réglages encore présents.
    const ids = new Set(all.value.map((t) => t.id));
    pending.value = new Set([...pending.value].filter((id) => ids.has(id)));
  } catch (e: unknown) {
    overview.value = null;
    loadError.value = isTauriContext()
      ? (e instanceof Error ? e.message : String(e))
      : "Les réglages Windows ne sont disponibles que dans l'application.";
  } finally {
    loading.value = false;
  }
}

function toggle(t: TweakView) {
  const next = new Set(pending.value);
  if (next.has(t.id)) next.delete(t.id);
  else next.add(t.id);
  pending.value = next;
}

function toggleRisk(r: TweakRisk) {
  risks.value = risks.value.includes(r) ? risks.value.filter((x) => x !== r) : [...risks.value, r];
}

const PRESETS = [
  { id: "oneclick", label: "1 clic", hint: "Réglages sûrs recommandés" },
  { id: "confidentialite", label: "Confidentialité", hint: "Télémétrie, publicité, IA" },
  { id: "bureautique", label: "Bureautique", hint: "Sûrs, sans réglage jeu" },
  { id: "gaming", label: "Gaming", hint: "Réglages jeu, sans les avancés" },
  { id: "hybride", label: "Hybride", hint: "Bureautique + jeu" },
];

async function selectPreset(id: string, label: string) {
  try {
    const ids = await invoke<string[]>("tweaks_preset", { name: id });
    const { next, added } = addPreset(all.value, ids, pending.value);
    pending.value = next;
    if (added > 0) notify.info(`Profil ${label}`, `${added} réglage(s) ajouté(s) à la sélection. Rien n'est encore appliqué.`);
    else notify.info(`Profil ${label}`, "Tous les réglages de ce profil sont déjà en place ou sélectionnés.");
  } catch (e: unknown) {
    notify.error(`Profil ${label}`, e instanceof Error ? e.message : String(e));
  }
}

// ── Relecture puis application ────────────────────────────────────────────────
const review = ref(false);
const previews = ref<TweakPreview[]>([]);
const previewLoading = ref(false);
const previewError = ref("");
const confirmAdvanced = ref(false);
const running = ref(false);
const restorePointProblem = ref("");
const lastRuns = ref<{ title: string; run: TweaksRun }[]>([]);

const advancedSelected = computed(() => split.value.toApply.filter((t) => t.risk === "Avance"));
const rebootSelected = computed(() => [...split.value.toApply, ...split.value.toRevert].some((t) => t.reboot));
const canApply = computed(() => !running.value && !previewLoading.value && previewError.value === ""
  && (advancedSelected.value.length === 0 || confirmAdvanced.value));

async function openReview() {
  review.value = true;
  confirmAdvanced.value = false;
  restorePointProblem.value = "";
  previewError.value = "";
  previews.value = [];
  const ids = split.value.toApply.map((t) => t.id);
  if (ids.length === 0) return;
  previewLoading.value = true;
  try {
    previews.value = await invoke<TweakPreview[]>("tweaks_preview", { ids });
  } catch (e: unknown) {
    // Sans relecture possible, on n'applique pas à l'aveugle.
    previewError.value = e instanceof Error ? e.message : String(e);
  } finally {
    previewLoading.value = false;
  }
}

async function run(withoutRestorePoint: boolean) {
  running.value = true;
  restorePointProblem.value = "";
  const runs: { title: string; run: TweaksRun }[] = [];
  try {
    const toRevert = split.value.toRevert.map((t) => t.id);
    const toApply = split.value.toApply.map((t) => t.id);
    if (toApply.length > 0) {
      const r = await invoke<TweaksRun>("tweaks_apply", {
        ids: toApply, allowAdvanced: confirmAdvanced.value, withoutRestorePoint,
      });
      runs.push({ title: runSummary(r, "appliqué"), run: r });
    }
    if (toRevert.length > 0) {
      const r = await invoke<TweaksRun>("tweaks_revert", { ids: toRevert });
      runs.push({ title: runSummary(r, "annulé"), run: r });
    }
    lastRuns.value = runs;
    const failed = runs.flatMap((x) => x.run.results).filter((r) => !r.success);
    // Ce qui a échoué reste sélectionné pour pouvoir réessayer ; le reste est retiré.
    pending.value = new Set(failed.map((r) => r.id));
    review.value = false;
    if (failed.length === 0) notify.success("Réglages Windows", runs.map((x) => x.title).join(" · "));
    else notify.warning("Réglages Windows", `${failed.length} réglage(s) en échec : voir le compte rendu.`);
    await load();
  } catch (e: unknown) {
    const msg = e instanceof Error ? e.message : String(e);
    if (isRestorePointError(msg)) restorePointProblem.value = restorePointDetail(msg);
    else notify.error("Réglages Windows", msg.slice(0, 200));
    // Une partie a pu passer avant l'erreur : on relit l'état réel.
    if (runs.length > 0) { lastRuns.value = runs; await load(); }
  } finally {
    running.value = false;
  }
}

function revertAll() {
  pending.value = new Set(all.value.filter((t) => t.applied).map((t) => t.id));
  stateFilter.value = "selected";
  void openReview();
}

onMounted(load);
</script>

<template>
  <NCard>
    <template #header>
      <div class="tw-head">
        <div class="tw-title">
          <div class="tw-badge"><Shield :size="14" /></div>
          <span>Réglages Windows réversibles</span>
          <span v-if="overview" class="tw-count">{{ all.length }} réglages · {{ appliedCount }} appliqué(s) par NiTriTe</span>
        </div>
        <NButton variant="ghost" size="sm" :loading="loading" @click="load"><RefreshCw :size="13" /> Actualiser</NButton>
      </div>
    </template>

    <p class="tw-intro">
      Les interrupteurs ne changent rien tout de suite : ils préparent une sélection que vous relisez avant d'appliquer.
      Un point de restauration est créé avant le premier changement. La valeur d'origine de chaque réglage est mémorisée
      dans le dossier de NiTriTe (rien n'est écrit sur ce PC) : un réglage s'annule plus tard depuis cette même copie de NiTriTe.
    </p>

    <div v-if="loading && !overview" class="tw-state"><NSpinner :size="16" /> Lecture des réglages…</div>
    <div v-else-if="loadError" class="tw-state tw-state--err"><AlertTriangle :size="15" /> {{ loadError }}</div>

    <template v-else-if="overview">
      <div class="tw-presets">
        <span class="tw-label">Présélection :</span>
        <NButton v-for="p in PRESETS" :key="p.id" variant="secondary" size="sm" :title="p.hint" @click="selectPreset(p.id, p.label)">{{ p.label }}</NButton>
        <NButton v-if="appliedCount > 0" variant="ghost" size="sm" class="tw-revert-all" @click="revertAll"><RotateCcw :size="13" /> Tout annuler ({{ appliedCount }})</NButton>
      </div>

      <div class="tw-filters">
        <label class="tw-search">
          <Search :size="14" />
          <input v-model="search" type="search" placeholder="Rechercher un réglage (télémétrie, Copilot, widgets…)" aria-label="Rechercher un réglage" />
        </label>
        <select v-model="category" class="tw-select" aria-label="Catégorie">
          <option value="">Toutes les catégories</option>
          <option v-for="c in categories" :key="c" :value="c">{{ c }}</option>
        </select>
        <select v-model="stateFilter" class="tw-select" aria-label="État">
          <option value="all">Tous</option>
          <option value="todo">Pas encore en place</option>
          <option value="applied">Appliqués par NiTriTe</option>
          <option value="selected">Sélection en attente</option>
        </select>
        <div class="tw-risks">
          <button
            v-for="r in (['Sur', 'Modere', 'Avance'] as TweakRisk[])" :key="r" type="button"
            class="tw-risk" :class="[`tw-risk--${r}`, { 'tw-risk--on': risks.includes(r) }]"
            :title="RISK_HINT[r]" :aria-pressed="risks.includes(r)" @click="toggleRisk(r)"
          >{{ RISK_LABEL[r] }}</button>
        </div>
      </div>

      <JobInline kind="tweaks" />

      <div v-if="lastRuns.length > 0" class="tw-report">
        <div class="tw-report-head">
          <strong>Compte rendu</strong>
          <button type="button" class="tw-link" @click="lastRuns = []">Masquer</button>
        </div>
        <div v-for="(r, i) in lastRuns" :key="i" class="tw-report-run">
          <div class="tw-report-title">{{ r.title }}</div>
          <div v-if="r.run.restore_point === 'cree'" class="tw-report-note">Point de restauration créé avant les changements.</div>
          <div v-else-if="r.run.restore_point === 'ignore'" class="tw-report-note tw-warn">Appliqué sans point de restauration (choix confirmé).</div>
          <div v-if="r.run.reboot_needed" class="tw-report-note tw-warn">Un redémarrage est nécessaire pour que tout prenne effet.</div>
          <ul>
            <li v-for="o in r.run.results" :key="o.id" :class="o.success ? 'tw-ok' : 'tw-ko'">
              <component :is="o.success ? CheckCircle : XCircle" :size="13" />
              <span class="tw-report-name">{{ o.name }}</span>
              <span class="tw-report-msg">{{ o.message }}</span>
            </li>
          </ul>
        </div>
      </div>

      <div v-if="groups.length === 0" class="tw-state">Aucun réglage ne correspond à ces filtres.</div>

      <div v-for="g in groups" :key="g.category" class="tw-group">
        <button type="button" class="tw-group-head" :aria-expanded="isOpen(g.category)" @click="open[g.category] = !open[g.category]">
          <component :is="isOpen(g.category) ? ChevronDown : ChevronRight" :size="15" />
          <span class="tw-group-name">{{ g.category }}</span>
          <span class="tw-group-count">{{ g.items.length }} réglage(s)<template v-if="g.applied > 0"> · {{ g.applied }} appliqué(s)</template></span>
        </button>
        <div v-if="isOpen(g.category)" class="tw-rows">
          <div v-for="t in g.items" :key="t.id" class="tw-row" :class="{ 'tw-row--pending': pending.has(t.id) }">
            <NToggle :model-value="wanted(t, pending)" :aria-label="t.name" @update:model-value="toggle(t)" />
            <div class="tw-row-main">
              <div class="tw-row-name">
                {{ t.name }}
                <NBadge :variant="RISK_VARIANT[t.risk]" :title="RISK_HINT[t.risk]">{{ RISK_LABEL[t.risk] }}</NBadge>
                <NBadge v-if="t.applied" variant="accent">Appliqué</NBadge>
                <NBadge v-else-if="t.in_place" variant="info" title="Ces valeurs sont déjà en place sans que NiTriTe les ait posées (autre outil ou stratégie)">Déjà en place</NBadge>
                <NBadge v-if="t.reboot" variant="neutral">Redémarrage</NBadge>
                <NBadge v-if="t.protected" variant="neutral" title="Impression, Bluetooth, partages réseau, mises à jour ou protection de Windows : jamais dans un profil">Hors profils</NBadge>
                <span v-if="pending.has(t.id)" class="tw-pending">{{ t.applied ? "sera annulé" : "sera appliqué" }}</span>
              </div>
              <div class="tw-row-desc">{{ t.description }}</div>
            </div>
          </div>
        </div>
      </div>

      <div v-if="pending.size > 0" class="tw-bar">
        <span>
          <strong>{{ split.toApply.length }}</strong> à appliquer<template v-if="split.toRevert.length > 0"> · <strong>{{ split.toRevert.length }}</strong> à annuler</template>
        </span>
        <div class="tw-bar-actions">
          <NButton variant="ghost" size="sm" @click="pending = new Set()">Vider la sélection</NButton>
          <NButton variant="primary" size="sm" @click="openReview">Voir et appliquer</NButton>
        </div>
      </div>
    </template>

    <NModal :open="review" title="Relire avant d'appliquer" width="760px" @close="running ? null : (review = false)">
      <div class="tw-review">
        <div v-if="split.toApply.length > 0" class="tw-review-block">
          <h4>À appliquer ({{ split.toApply.length }})</h4>
          <div v-if="previewLoading" class="tw-state"><NSpinner :size="14" /> Lecture des valeurs actuelles…</div>
          <div v-else-if="previewError" class="tw-state tw-state--err"><AlertTriangle :size="14" /> Relecture impossible, rien ne sera appliqué : {{ previewError }}</div>
          <div v-for="p in previews" :key="p.id" class="tw-review-item">
            <div class="tw-review-name">{{ p.name }} <NBadge :variant="RISK_VARIANT[p.risk]">{{ RISK_LABEL[p.risk] }}</NBadge></div>
            <ul><li v-for="(l, i) in p.lines" :key="i">{{ l }}</li></ul>
          </div>
        </div>
        <div v-if="split.toRevert.length > 0" class="tw-review-block">
          <h4>À annuler ({{ split.toRevert.length }})</h4>
          <ul class="tw-review-revert"><li v-for="t in split.toRevert" :key="t.id">{{ t.name }} — remis à sa valeur d'origine</li></ul>
        </div>

        <label v-if="advancedSelected.length > 0" class="tw-advanced">
          <input v-model="confirmAdvanced" type="checkbox" />
          <span>
            <strong>{{ advancedSelected.length }} réglage(s) avancé(s)</strong> dans la sélection
            ({{ advancedSelected.map((t) => t.name).join(" ; ") }}). Je confirme les appliquer en connaissance de cause.
          </span>
        </label>
        <div v-if="rebootSelected" class="tw-note"><AlertTriangle :size="13" /> Certains réglages ne prennent effet qu'après un redémarrage.</div>
        <div v-if="split.toApply.length > 0" class="tw-note">Un point de restauration Windows est créé avant le premier changement de la session.</div>

        <div v-if="restorePointProblem" class="tw-rp">
          <AlertTriangle :size="15" />
          <div>
            <strong>Point de restauration impossible, rien n'a été modifié.</strong>
            <div class="tw-rp-detail">{{ restorePointProblem }}</div>
            <div>Chaque réglage reste annulable depuis cette page, mais sans filet Windows en cas de problème.</div>
            <NButton variant="warning" size="sm" :loading="running" @click="run(true)">Continuer sans point de restauration</NButton>
          </div>
        </div>

        <div class="tw-review-actions">
          <NButton variant="ghost" size="sm" :disabled="running" @click="review = false">Retour</NButton>
          <NButton variant="primary" size="sm" :loading="running" :disabled="!canApply" @click="run(false)">Appliquer</NButton>
        </div>
      </div>
    </NModal>
  </NCard>
</template>

<style scoped>
.tw-head { display: flex; align-items: center; justify-content: space-between; gap: 12px; width: 100%; }
.tw-title { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; min-width: 0; }
.tw-badge { width: 24px; height: 24px; border-radius: 6px; display: grid; place-items: center; color: #fff; background: linear-gradient(135deg, #8b5cf6, #6d28d9); flex: none; }
.tw-count { font-size: 11px; color: var(--text-muted); font-weight: 400; }
.tw-intro { font-size: 12px; color: var(--text-secondary); margin: 0 0 12px; line-height: 1.5; }
.tw-state { display: flex; align-items: center; gap: 8px; font-size: 12px; color: var(--text-secondary); padding: 10px 0; }
.tw-state--err { color: var(--danger); }
.tw-presets { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; margin-bottom: 10px; }
.tw-label { font-size: 12px; color: var(--text-muted); }
.tw-revert-all { margin-left: auto; }
.tw-filters { display: flex; gap: 8px; flex-wrap: wrap; align-items: center; margin-bottom: 12px; }
.tw-search { flex: 1 1 260px; display: flex; align-items: center; gap: 6px; padding: 0 10px; height: 32px; border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--bg-tertiary); color: var(--text-muted); }
.tw-search input { flex: 1; min-width: 0; border: 0; outline: 0; background: transparent; color: var(--text-primary); font-size: 12px; }
.tw-search:focus-within { border-color: var(--accent-primary); }
.tw-select { height: 32px; padding: 0 8px; border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--bg-tertiary); color: var(--text-primary); font-size: 12px; max-width: 100%; }
.tw-risks { display: flex; gap: 4px; }
.tw-risk { height: 32px; padding: 0 10px; border: 1px solid var(--border); border-radius: var(--radius-sm); background: transparent; color: var(--text-secondary); font-size: 12px; cursor: pointer; }
.tw-risk--on.tw-risk--Sur { border-color: var(--success); color: var(--success); }
.tw-risk--on.tw-risk--Modere { border-color: var(--warning); color: var(--warning); }
.tw-risk--on.tw-risk--Avance { border-color: var(--danger); color: var(--danger); }
.tw-group { border: 1px solid var(--border); border-radius: var(--radius-sm); margin-bottom: 6px; overflow: hidden; }
.tw-group-head { width: 100%; display: flex; align-items: center; gap: 8px; padding: 8px 10px; background: var(--bg-tertiary); border: 0; color: var(--text-primary); cursor: pointer; text-align: left; font-size: 13px; }
.tw-group-name { font-weight: 600; }
.tw-group-count { margin-left: auto; font-size: 11px; color: var(--text-muted); white-space: nowrap; }
.tw-rows { display: flex; flex-direction: column; }
.tw-row { display: flex; gap: 10px; align-items: flex-start; padding: 8px 10px; border-top: 1px solid var(--border); }
.tw-row--pending { background: rgba(249, 115, 22, 0.07); }
.tw-row-main { min-width: 0; flex: 1; }
.tw-row-name { font-size: 12.5px; color: var(--text-primary); display: flex; align-items: center; gap: 6px; flex-wrap: wrap; overflow-wrap: anywhere; }
.tw-row-desc { font-size: 11.5px; color: var(--text-secondary); margin-top: 2px; line-height: 1.45; overflow-wrap: anywhere; }
.tw-pending { font-size: 11px; color: var(--accent-primary); font-weight: 600; }
.tw-bar { position: sticky; bottom: 0; display: flex; align-items: center; justify-content: space-between; gap: 10px; flex-wrap: wrap; margin-top: 10px; padding: 10px 12px; border: 1px solid var(--accent-primary); border-radius: var(--radius-sm); background: var(--bg-secondary); font-size: 12.5px; color: var(--text-primary); z-index: 2; }
.tw-bar-actions { display: flex; gap: 6px; }
.tw-report { border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 10px 12px; margin-bottom: 10px; font-size: 12px; }
.tw-report-head { display: flex; justify-content: space-between; align-items: center; margin-bottom: 6px; color: var(--text-primary); }
.tw-link { background: none; border: 0; color: var(--accent-primary); cursor: pointer; font-size: 11.5px; padding: 0; }
.tw-report-title { font-weight: 600; color: var(--text-primary); margin-top: 4px; }
.tw-report-note { color: var(--text-secondary); margin-top: 2px; }
.tw-warn { color: var(--warning); }
.tw-report ul { list-style: none; margin: 6px 0 0; padding: 0; max-height: 220px; overflow: auto; }
.tw-report li { display: grid; grid-template-columns: 16px minmax(0, 1fr) minmax(0, 1.2fr); gap: 6px; align-items: start; padding: 2px 0; }
.tw-ok { color: var(--success); }
.tw-ko { color: var(--danger); }
.tw-report-name { color: var(--text-primary); overflow-wrap: anywhere; }
.tw-report-msg { color: var(--text-secondary); overflow-wrap: anywhere; }
.tw-ko .tw-report-msg { color: var(--danger); }
.tw-review { display: flex; flex-direction: column; gap: 12px; font-size: 12px; color: var(--text-primary); }
.tw-review-block { max-height: min(300px, 32vh); overflow: auto; border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 8px 10px; }
.tw-review h4 { margin: 0 0 6px; font-size: 12.5px; }
.tw-review-item { margin-bottom: 8px; }
.tw-review-name { font-weight: 600; display: flex; gap: 6px; align-items: center; flex-wrap: wrap; }
.tw-review-item ul, .tw-review-revert { margin: 3px 0 0; padding-left: 16px; color: var(--text-secondary); }
.tw-review-item li { font-family: var(--font-mono, monospace); font-size: 11px; overflow-wrap: anywhere; }
.tw-advanced { display: flex; gap: 8px; align-items: flex-start; padding: 8px 10px; border: 1px solid var(--danger); border-radius: var(--radius-sm); cursor: pointer; }
.tw-note { display: flex; gap: 6px; align-items: center; color: var(--text-secondary); }
.tw-rp { display: flex; gap: 8px; padding: 10px; border: 1px solid var(--warning); border-radius: var(--radius-sm); color: var(--text-primary); }
.tw-rp > div { display: flex; flex-direction: column; gap: 6px; align-items: flex-start; min-width: 0; }
.tw-rp-detail { color: var(--text-secondary); overflow-wrap: anywhere; }
.tw-review-actions { display: flex; justify-content: flex-end; gap: 8px; }
</style>
