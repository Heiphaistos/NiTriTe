<script setup lang="ts">
import { ref, computed, onMounted } from "vue";
import { invoke, invokeRaw } from "@/utils/invoke";
import NButton from "@/components/ui/NButton.vue";
import NSpinner from "@/components/ui/NSpinner.vue";
import NBadge from "@/components/ui/NBadge.vue";
import JobInline from "@/components/shared/JobInline.vue";
import { useNotificationStore } from "@/stores/notifications";
import {
  HardDrive, RefreshCw, Thermometer, Clock, Shield,
  Zap, Trash2, Plus, Edit2, RotateCcw, AlertTriangle,
  Maximize2, Download, Upload, Search, Activity,
} from "lucide-vue-next";

const notify = useNotificationStore();

interface DiskSmartInfo {
  disk_index: number; label: string; health: string;
  temperature?: number; power_on_hours?: number; serial: string;
  size_gb: number; media_type: string;
  /** Usure en % consommé (0 = neuf). */
  wear_level?: number | null;
  /** Attribut SMART 5 ; absent si le disque ne l'expose pas (NVMe, boîtier USB). */
  reallocated_sectors?: number | null;
  pending_sectors?: number | null;
  read_errors_total?: number | null;
  bus_type: string; is_removable: boolean;
}
interface PartitionDetail {
  disk_index: number; part_index: number; disk_label: string;
  letter: string; label: string; size_gb: number; free_gb: number;
  file_system: string; part_type: string; is_system: boolean; is_boot: boolean; health: string;
  disk_unique_id: string;
}

const smart = ref<DiskSmartInfo[]>([]);
const partitions = ref<PartitionDetail[]>([]);
const loading = ref(false);
const opLoading = ref(false);

// ── Modals ─────────────────────────────────────────────────────────────────────
const modalFormat = ref(false);
const modalLetter = ref(false);
const modalCreate = ref(false);
const modalDelete = ref(false);
const modalInit   = ref(false);

const targetPart = ref<PartitionDetail | null>(null);
const fmtFs      = ref("NTFS");
const fmtLabel   = ref("");
const newLetter  = ref("");
const newSizeMb  = ref<number | undefined>(undefined);
const initStyle  = ref("GPT");
const confirmTxt = ref("");

// ── Computed ───────────────────────────────────────────────────────────────────
const diskGroups = computed(() => {
  const map = new Map<number, { label: string; parts: PartitionDetail[] }>();
  for (const p of partitions.value) {
    if (!map.has(p.disk_index)) map.set(p.disk_index, { label: p.disk_label, parts: [] });
    map.get(p.disk_index)!.parts.push(p);
  }
  return Array.from(map.entries()).map(([idx, g]) => ({ idx, label: g.label, parts: g.parts }));
});

/** Identifiant stable du disque, renvoyé au backend qui le revérifie avant
 *  d'agir (les numéros de disque changent au branchement d'un disque USB). */
function diskId(idx: number): string {
  return partitions.value.find(p => p.disk_index === idx)?.disk_unique_id ?? "";
}
/** « Clé USB » vs « Disque USB » : BusType vaut USB pour les deux, seul
 *  is_removable (Win32_DiskDrive « Removable Media ») les distingue. */
function diskKind(idx: number): string {
  const d = smart.value.find(x => x.disk_index === idx);
  if (!d) return "";
  if (d.bus_type === "USB") return d.is_removable ? "Clé USB / carte" : "Disque externe USB";
  return d.bus_type;
}

// ── Load ───────────────────────────────────────────────────────────────────────
async function loadAll() {
  loading.value = true;
  try {
    [smart.value, partitions.value] = await Promise.all([
      invoke<DiskSmartInfo[]>("get_disks_smart"),
      invoke<PartitionDetail[]>("get_partition_list"),
    ]);
  } catch (e: unknown) { notify.error("Erreur chargement", String(e)); }
  loading.value = false;
}

onMounted(loadAll);

// ── Opérations ─────────────────────────────────────────────────────────────────
function openFormat(p: PartitionDetail) {
  targetPart.value = p; fmtFs.value = "NTFS"; fmtLabel.value = p.label; confirmTxt.value = "";
  modalFormat.value = true;
}
function openLetter(p: PartitionDetail) {
  targetPart.value = p; newLetter.value = ""; modalLetter.value = true;
}
function openCreate(p: PartitionDetail) {
  targetPart.value = p; newSizeMb.value = undefined; modalCreate.value = true;
}
function openDelete(p: PartitionDetail) {
  targetPart.value = p; confirmTxt.value = ""; modalDelete.value = true;
}
function openInit(idx: number, label: string) {
  targetPart.value = { disk_index: idx, part_index: 0, disk_label: label, letter: "", label: "", size_gb: 0, free_gb: 0, file_system: "", part_type: "", is_system: false, is_boot: false, health: "", disk_unique_id: diskId(idx) };
  initStyle.value = "GPT"; confirmTxt.value = ""; modalInit.value = true;
}

async function doFormat() {
  // Formater efface les données aussi définitivement que Supprimer/Initialiser
  // (mêmes modaux, même mention "effacées définitivement") — même exigence de
  // saisie exacte pour rester cohérent, plutôt qu'un simple clic sur "Formater".
  if (!targetPart.value || confirmTxt.value !== "FORMATER") return;
  opLoading.value = true;
  try {
    // invokeRaw : invoke() coupe à 30 s côté interface alors que le formatage
    // continue — l'UI affichait une erreur et permettait de relancer.
    await invokeRaw("format_partition_cmd", { letter: targetPart.value.letter, fs: fmtFs.value, label: fmtLabel.value, expectedDiskId: targetPart.value.disk_unique_id });
    notify.success("Formatage terminé", `${targetPart.value.letter} formaté en ${fmtFs.value}`);
    modalFormat.value = false; await loadAll();
  } catch (e: unknown) { notify.error("Erreur formatage", String(e)); }
  finally { opLoading.value = false; }
}

async function doAssignLetter() {
  if (!targetPart.value || !newLetter.value) return;
  opLoading.value = true;
  try {
    await invokeRaw("assign_drive_letter_cmd", { diskIndex: targetPart.value.disk_index, partIndex: targetPart.value.part_index, letter: newLetter.value, expectedDiskId: targetPart.value.disk_unique_id });
    notify.success("Lettre assignée", `${newLetter.value.toUpperCase()}: attribuée`);
    modalLetter.value = false; await loadAll();
  } catch (e: unknown) { notify.error("Erreur", String(e)); }
  finally { opLoading.value = false; }
}

async function doCreate() {
  if (!targetPart.value) return;
  opLoading.value = true;
  try {
    await invokeRaw("create_partition_cmd", { diskIndex: targetPart.value.disk_index, sizeMb: newSizeMb.value ?? null, expectedDiskId: targetPart.value.disk_unique_id });
    notify.success("Partition créée", "NTFS — lettre assignée automatiquement");
    modalCreate.value = false; await loadAll();
  } catch (e: unknown) { notify.error("Erreur création", String(e)); }
  finally { opLoading.value = false; }
}

async function doDelete() {
  if (!targetPart.value || confirmTxt.value !== "SUPPRIMER") return;
  opLoading.value = true;
  try {
    await invokeRaw("delete_partition_cmd", { diskIndex: targetPart.value.disk_index, partIndex: targetPart.value.part_index, expectedDiskId: targetPart.value.disk_unique_id });
    notify.success("Partition supprimée", `Disque ${targetPart.value.disk_index} — partition ${targetPart.value.part_index}`);
    modalDelete.value = false; await loadAll();
  } catch (e: unknown) { notify.error("Erreur suppression", String(e)); }
  finally { opLoading.value = false; }
}

async function doInit() {
  if (!targetPart.value || confirmTxt.value !== "INITIALISER") return;
  opLoading.value = true;
  try {
    await invokeRaw("initialize_disk_cmd", { diskIndex: targetPart.value.disk_index, style: initStyle.value, expectedDiskId: targetPart.value.disk_unique_id });
    notify.success("Disque initialisé", `Disque ${targetPart.value.disk_index} — ${initStyle.value}`);
    modalInit.value = false; await loadAll();
  } catch (e: unknown) { notify.error("Erreur init", String(e)); }
  finally { opLoading.value = false; }
}

// ── Resize partition ───────────────────────────────────────────────────────────
const modalResize = ref(false);
interface SizeLimits { min_bytes: number; max_bytes: number; current_bytes: number; }
const resizeLimits = ref<SizeLimits | null>(null);
const resizeSizeMb = ref(0);

async function openResize(p: PartitionDetail) {
  targetPart.value = p; resizeLimits.value = null; opLoading.value = true;
  try {
    resizeLimits.value = await invoke<SizeLimits>("get_partition_resize_limits_cmd", {
      diskIndex: p.disk_index, partIndex: p.part_index,
    });
    resizeSizeMb.value = Math.round((resizeLimits.value.current_bytes) / (1024 * 1024));
    modalResize.value = true;
  } catch (e: unknown) { notify.error("Limites de resize", String(e)); }
  opLoading.value = false;
}
async function doResize() {
  if (!targetPart.value || resizeSizeMb.value <= 0) return;
  opLoading.value = true;
  try {
    await invokeRaw("resize_partition_cmd", {
      diskIndex: targetPart.value.disk_index,
      partIndex: targetPart.value.part_index,
      newSizeMb: resizeSizeMb.value,
      expectedDiskId: targetPart.value.disk_unique_id,
    });
    notify.success("Partition redimensionnée", `${targetPart.value.letter} → ${resizeSizeMb.value} Mo`);
    modalResize.value = false; await loadAll();
  } catch (e: unknown) { notify.error("Erreur resize", String(e)); }
  finally { opLoading.value = false; }
}

// ── MBR Backup / Restore ────────────────────────────────────────────────────────
const modalMbr = ref(false);
const mbrDiskIndex = ref(0);
const mbrOutputPath = ref("C:\\NiTriTe\\MBR_backup_disk0.bin");
const mbrRestorePath = ref("");
const mbrMode = ref<"backup" | "restore">("backup");

function openMbr(diskIdx: number, mode: "backup" | "restore") {
  mbrDiskIndex.value = diskIdx;
  mbrMode.value = mode;
  mbrOutputPath.value = `C:\\NiTriTe\\MBR_backup_disk${diskIdx}.bin`;
  mbrRestorePath.value = "";
  confirmTxt.value = "";
  modalMbr.value = true;
}
async function doMbrOp() {
  // Restaurer un MBR incorrect peut rendre le disque non-démarrable — même
  // exigence de saisie exacte que Format/Delete/Init dans ce même fichier
  // (cycle 18), qui n'était jusqu'ici appliquée qu'à ces 3 actions.
  if (mbrMode.value === "restore" && confirmTxt.value !== "RESTAURER") return;
  opLoading.value = true;
  try {
    if (mbrMode.value === "backup") {
      const res = await invoke<string>("backup_mbr_cmd", { diskIndex: mbrDiskIndex.value, outputPath: mbrOutputPath.value });
      notify.success("MBR sauvegardé", res);
    } else {
      const res = await invokeRaw<string>("restore_mbr_cmd", { diskIndex: mbrDiskIndex.value, mbrPath: mbrRestorePath.value, expectedDiskId: diskId(mbrDiskIndex.value) });
      notify.success("MBR restauré", res);
    }
    modalMbr.value = false;
  } catch (e: unknown) { notify.error("Erreur MBR", String(e)); }
  finally { opLoading.value = false; }
}

// ── Scan partitions perdues ─────────────────────────────────────────────────────
interface LostPartition { disk_index: number; offset_bytes: number; size_bytes: number; signature: string; fs_hint: string; description: string; }
const lostPartitions = ref<LostPartition[]>([]);
const scanningLost = ref(false);
const scannedDisk = ref<number | null>(null);

async function doScanLost(diskIdx: number) {
  scanningLost.value = true; scannedDisk.value = diskIdx;
  try {
    lostPartitions.value = await invoke<LostPartition[]>("scan_lost_partitions_cmd", { diskIndex: diskIdx });
    if (lostPartitions.value.length === 0) notify.info("Aucune zone non allouée", "Tout l'espace de ce disque est attribué à une partition.");
    else notify.info("Zones non allouées", `${lostPartitions.value.length} zone(s) sans partition sur ce disque.`);
  } catch (e: unknown) { notify.error("Erreur scan", String(e)); }
  finally { scanningLost.value = false; }
}

const fmtBytes = (b: number) => b >= 1_073_741_824 ? `${(b / 1_073_741_824).toFixed(1)} GB` : b >= 1_048_576 ? `${(b / 1_048_576).toFixed(1)} MB` : `${(b / 1024).toFixed(0)} KB`;

// ── Test de surface (lecture seule) ─────────────────────────────────────────────
interface SurfaceResult {
  drive: string; total_blocks: number; tested_blocks: number; bad_blocks: number; slow_blocks: number;
  error: string; cancelled: boolean;
}
const surfaceResult = ref<SurfaceResult | null>(null);
const surfaceRunning = ref(false);

async function doSurfaceTest(p: PartitionDetail) {
  if (surfaceRunning.value || !p.letter) return;
  surfaceRunning.value = true; surfaceResult.value = null;
  try {
    const r = await invokeRaw<SurfaceResult>("surface_test_volume_cmd", { driveLetter: p.letter });
    surfaceResult.value = r;
    if (r.error) notify.error("Test de surface impossible", r.error);
    else if (r.cancelled) notify.warning("Test de surface arrêté", `${r.tested_blocks.toLocaleString("fr-FR")} blocs lus sur ${r.total_blocks.toLocaleString("fr-FR")}.`);
    else if (r.bad_blocks > 0) notify.error(`Volume ${r.drive}: ${r.bad_blocks} bloc(s) illisible(s)`, "Sauvegardez les données et remplacez le disque.");
    else notify.success(`Volume ${r.drive}: aucun bloc illisible`, `${r.total_blocks.toLocaleString("fr-FR")} blocs de 64 Ko lus${r.slow_blocks ? `, ${r.slow_blocks} lent(s)` : ""}.`);
  } catch (e: unknown) { notify.error("Erreur test de surface", String(e)); }
  finally { surfaceRunning.value = false; }
}

/** Disque et volume concernés, rappelés dans chaque fenêtre de confirmation. */
function describePart(p: PartitionDetail | null): string {
  if (!p) return "";
  const bits = [
    p.letter ? `Lecteur ${p.letter}` : `Partition ${p.part_index}`,
    p.label ? `« ${p.label} »` : "sans nom",
    formatGb(p.size_gb),
    p.file_system || "",
    `Disque ${p.disk_index} — ${p.disk_label || "sans nom"}${diskKind(p.disk_index) ? ` (${diskKind(p.disk_index)})` : ""}`,
  ];
  return bits.filter(Boolean).join(" · ");
}

// ── Helpers ────────────────────────────────────────────────────────────────────
function formatGb(n: number) { return n >= 1000 ? `${(n / 1000).toFixed(1)} To` : `${n.toFixed(1)} Go`; }
function usedPct(p: PartitionDetail) { return p.size_gb > 0 ? Math.round(((p.size_gb - p.free_gb) / p.size_gb) * 100) : 0; }

function healthVariant(h: string): "success" | "warning" | "danger" | "default" {
  if (!h || h === "Unknown") return "default";
  h = h.toLowerCase();
  if (h.includes("healthy") || h === "ok") return "success";
  if (h.includes("warning")) return "warning";
  if (h.includes("unhealthy") || h.includes("error")) return "danger";
  return "default";
}
function smartColor(h: string) {
  h = h?.toLowerCase() ?? "";
  if (h.includes("healthy")) return "var(--success)";
  if (h.includes("warning")) return "var(--warning)";
  if (h.includes("unhealthy")) return "var(--danger)";
  return "var(--text-muted)";
}
function typeLabel(t: string) {
  const map: Record<string, string> = { Basic: "Base", System: "Système", Recovery: "Récup.", IFS: "IFS", Unknown: "?", Unallocated: "Non alloué", GPT: "GPT" };
  return map[t] ?? t;
}
function typeColor(t: string) {
  if (t === "System") return "var(--danger)";
  if (t === "Recovery") return "var(--warning)";
  if (t === "Unallocated") return "var(--text-muted)";
  return "var(--accent-primary)";
}
</script>

<template>
  <div class="partition-mgr">

    <!-- Bannière admin -->
    <div class="admin-banner">
      <Shield :size="13" />
      <span><strong>Droits administrateur requis</strong> pour les opérations de partition (format, suppression, création). Lancez Nitrite en tant qu'administrateur si besoin.</span>
    </div>

    <!-- Toolbar -->
    <div class="toolbar">
      <NButton variant="ghost" size="sm" :loading="loading" @click="loadAll">
        <RefreshCw :size="13" /> Actualiser
      </NButton>
    </div>

    <div v-if="loading" class="loading-state"><NSpinner :size="20" /><span>Lecture des disques...</span></div>
    <template v-else>

      <!-- ══ SMART HEALTH ══ -->
      <div class="section-label">Santé des disques (SMART)</div>
      <div v-if="smart.length === 0" class="empty-small">Aucune donnée SMART disponible</div>
      <div v-else class="smart-grid">
        <div v-for="d in smart" :key="d.disk_index" class="smart-card">
          <div class="smart-header">
            <div class="smart-icon" :style="{ background: `color-mix(in srgb, ${smartColor(d.health)} 15%, transparent)`, color: smartColor(d.health) }">
              <HardDrive :size="18" />
            </div>
            <div class="smart-info">
              <span class="smart-name">{{ d.label || `Disque ${d.disk_index}` }}</span>
              <span class="smart-serial">{{ d.serial || '—' }}</span>
            </div>
            <NBadge :variant="healthVariant(d.health)" style="flex-shrink:0">{{ d.health || 'Unknown' }}</NBadge>
          </div>
          <div class="smart-stats">
            <div class="smart-stat">
              <span class="stat-label"><HardDrive :size="11" /> Type</span>
              <span class="stat-val">{{ d.media_type || 'Type inconnu' }}{{ d.bus_type ? ` · ${d.bus_type === 'USB' ? (d.is_removable ? 'Clé USB' : 'USB externe') : d.bus_type}` : '' }}</span>
            </div>
            <div class="smart-stat">
              <span class="stat-label"><Zap :size="11" /> Capacité</span>
              <span class="stat-val">{{ d.size_gb }} Go</span>
            </div>
            <div v-if="d.temperature != null" class="smart-stat" :class="{ warn: d.temperature > 55 }">
              <span class="stat-label"><Thermometer :size="11" /> Temp.</span>
              <span class="stat-val">{{ d.temperature }}°C</span>
            </div>
            <div v-if="d.power_on_hours != null" class="smart-stat">
              <span class="stat-label"><Clock :size="11" /> Heures</span>
              <span class="stat-val">{{ d.power_on_hours.toLocaleString("fr-FR") }} h</span>
            </div>
            <!-- Windows donne l'usure en % consommé (0 = neuf) : l'ancien affichage
                 « X % restant » était inversé et alertait sur les SSD neufs. -->
            <div v-if="d.wear_level != null" class="smart-stat" :class="{ warn: d.wear_level >= 80 }">
              <span class="stat-label"><Shield :size="11" /> Usure SSD</span>
              <span class="stat-val">{{ d.wear_level }} % usé · {{ Math.max(0, 100 - d.wear_level) }} % restant</span>
            </div>
            <div class="smart-stat" :class="{ warn: (d.reallocated_sectors ?? 0) > 0 }">
              <span class="stat-label"><AlertTriangle :size="11" /> Secteurs réalloués</span>
              <span class="stat-val">{{ d.reallocated_sectors != null ? d.reallocated_sectors.toLocaleString("fr-FR") : "non exposé par ce disque" }}</span>
            </div>
            <div v-if="d.pending_sectors != null" class="smart-stat" :class="{ warn: d.pending_sectors > 0 }">
              <span class="stat-label"><AlertTriangle :size="11" /> Secteurs en attente</span>
              <span class="stat-val">{{ d.pending_sectors.toLocaleString("fr-FR") }}</span>
            </div>
            <div v-if="d.read_errors_total != null && d.read_errors_total > 0" class="smart-stat">
              <span class="stat-label"><Activity :size="11" /> Erreurs de lecture (total)</span>
              <span class="stat-val">{{ d.read_errors_total.toLocaleString("fr-FR") }}</span>
            </div>
          </div>
        </div>
      </div>

      <!-- ══ PARTITIONS ══ -->
      <div class="section-label" style="margin-top:12px">Gestionnaire de partitions</div>
      <div v-if="diskGroups.length === 0" class="empty-small">Aucune partition détectée</div>
      <div v-else class="disk-groups">
        <div v-for="group in diskGroups" :key="group.idx" class="disk-group">
          <div class="disk-group-header">
            <HardDrive :size="14" />
            <span>Disque {{ group.idx }} — {{ group.label }}<template v-if="diskKind(group.idx)"> · {{ diskKind(group.idx) }}</template></span>
            <div class="disk-header-actions">
              <NButton variant="ghost" size="sm" @click="openMbr(group.idx, 'backup')" title="Sauvegarder MBR">
                <Download :size="11" /> MBR ↓
              </NButton>
              <NButton variant="ghost" size="sm" @click="openMbr(group.idx, 'restore')" title="Restaurer MBR">
                <Upload :size="11" /> MBR ↑
              </NButton>
              <NButton variant="ghost" size="sm" :loading="scanningLost && scannedDisk === group.idx" @click="doScanLost(group.idx)" title="Repérer les zones du disque sans partition">
                <Search :size="11" /> Zones non allouées
              </NButton>
              <NButton variant="ghost" size="sm" @click="openInit(group.idx, group.label)">
                <RotateCcw :size="11" /> Initialiser
              </NButton>
            </div>
          </div>
          <div class="parts-table">
            <div class="part-row hdr">
              <span>Lettre</span><span>Nom</span><span>Taille</span><span>Libre</span><span>FS</span><span>Type</span><span>Santé</span><span>Actions</span>
            </div>
            <div v-for="p in group.parts" :key="`${p.disk_index}-${p.part_index}`" class="part-row" :class="{ 'is-system': p.is_system || p.is_boot, 'is-unalloc': p.part_type === 'Unallocated' }">
              <span class="part-letter">{{ p.letter || '—' }}</span>
              <span class="part-name">
                {{ p.label || (p.part_type === 'Unallocated' ? 'Non alloué' : '—') }}
                <span v-if="p.is_boot" class="badge-mini boot">BOOT</span>
                <span v-if="p.is_system" class="badge-mini sys">SYS</span>
              </span>
              <span class="part-size">{{ formatGb(p.size_gb) }}</span>
              <span class="part-free">
                <template v-if="p.part_type !== 'Unallocated' && p.size_gb > 0">
                  {{ formatGb(p.free_gb) }}
                  <div class="mini-bar"><div class="mini-fill" :style="{ width: `${usedPct(p)}%`, background: usedPct(p) > 90 ? 'var(--danger)' : 'var(--accent-primary)' }" /></div>
                </template>
                <template v-else>—</template>
              </span>
              <span class="part-fs">{{ p.file_system || '—' }}</span>
              <span class="part-type" :style="{ color: typeColor(p.part_type) }">{{ typeLabel(p.part_type) }}</span>
              <span class="part-health">
                <NBadge :variant="healthVariant(p.health)" size="sm">{{ p.health }}</NBadge>
              </span>
              <span class="part-actions">
                <!-- Espace non alloué → Créer -->
                <template v-if="p.part_type === 'Unallocated'">
                  <NButton variant="primary" size="sm" @click="openCreate(p)"><Plus :size="11" /> Créer</NButton>
                </template>
                <!-- Partition existante → actions -->
                <template v-else>
                  <NButton v-if="!p.is_system && !p.is_boot && p.letter" variant="ghost" size="sm" style="color:var(--warning)" @click="openFormat(p)" title="Formater (efface tout le volume)" aria-label="Formater"><Zap :size="11" /></NButton>
                  <NButton variant="ghost" size="sm" @click="openLetter(p)" title="Assigner une lettre"><Edit2 :size="11" /></NButton>
                  <NButton v-if="p.letter" variant="ghost" size="sm" :disabled="surfaceRunning" @click="doSurfaceTest(p)" title="Test de surface : lit tout le volume, n'écrit rien"><Activity :size="11" /></NButton>
                  <NButton v-if="!p.is_system && !p.is_boot && p.file_system === 'NTFS'" variant="ghost" size="sm" @click="openResize(p)" title="Redimensionner"><Maximize2 :size="11" /></NButton>
                  <NButton v-if="!p.is_system && !p.is_boot" variant="ghost" size="sm" style="color:var(--danger)" @click="openDelete(p)" title="Supprimer"><Trash2 :size="11" /></NButton>
                </template>
              </span>
            </div>
          </div>
        </div>
      </div>

      <!-- ══ TEST DE SURFACE ══ -->
      <JobInline kind="surface" />
      <div v-if="surfaceResult && !surfaceResult.error" class="surface-result" :class="surfaceResult.bad_blocks > 0 ? 'bad' : surfaceResult.cancelled ? 'partial' : 'ok'">
        <strong>Test de surface du volume {{ surfaceResult.drive }}:</strong>
        {{ surfaceResult.tested_blocks.toLocaleString("fr-FR") }} bloc(s) de 64 Ko lus sur {{ surfaceResult.total_blocks.toLocaleString("fr-FR") }}
        — {{ surfaceResult.bad_blocks }} illisible(s), {{ surfaceResult.slow_blocks }} lent(s) (plus de 200 ms).
        <template v-if="surfaceResult.cancelled"> Test arrêté : le reste du volume n'a pas été vérifié.</template>
      </div>

      <!-- ══ PARTITIONS PERDUES ══ -->
      <template v-if="lostPartitions.length > 0">
        <div class="section-label" style="margin-top:12px;color:var(--warning)">
          <AlertTriangle :size="12" /> Zones non allouées (Disque {{ scannedDisk }})
        </div>
        <p class="lost-note">Ces zones n'appartiennent à aucune partition. Si une partition a disparu, ne créez rien dessus : utilisez TestDisk pour rechercher et restaurer l'ancienne table de partitions.</p>
        <div class="lost-list">
          <div v-for="lp in lostPartitions" :key="lp.offset_bytes" class="lost-item">
            <Activity :size="14" style="color:var(--warning);flex-shrink:0" />
            <div class="lost-info">
              <span class="lost-desc">{{ lp.description }}</span>
              <span class="lost-meta">{{ lp.fs_hint }} — début à {{ fmtBytes(lp.offset_bytes) }} — taille {{ fmtBytes(lp.size_bytes) }}</span>
            </div>
            <NBadge variant="warning">{{ lp.signature }}</NBadge>
          </div>
        </div>
      </template>
    </template>

    <!-- ══ MODAL FORMAT ══ -->
    <Teleport to="body">
      <div v-if="modalFormat" class="modal-backdrop" @click.self="modalFormat = false">
        <div class="modal">
          <p class="modal-title"><Zap :size="14" /> Formater {{ targetPart?.letter }}</p>
          <p class="modal-target">{{ describePart(targetPart) }}</p>
          <p class="modal-warn">⚠ Toutes les données sur ce lecteur seront <strong>effacées définitivement</strong>. Vérifiez le nom, la taille et le disque ci-dessus.</p>
          <div class="field"><label>Système de fichiers</label>
            <select v-model="fmtFs" class="sel">
              <option>NTFS</option><option>FAT32</option><option>exFAT</option>
            </select>
          </div>
          <div class="field"><label>Nom du volume</label>
            <input v-model="fmtLabel" class="inp" placeholder="Nouveau volume" />
          </div>
          <div class="field"><label>Tapez <code>FORMATER</code> pour confirmer</label>
            <input v-model="confirmTxt" class="inp" placeholder="FORMATER" />
          </div>
          <div class="modal-actions">
            <NButton variant="ghost" @click="modalFormat = false">Annuler</NButton>
            <NButton variant="primary" style="background:var(--danger)" :loading="opLoading" :disabled="confirmTxt !== 'FORMATER'" @click="doFormat">Formater</NButton>
          </div>
        </div>
      </div>

      <!-- ══ MODAL LETTRE ══ -->
      <div v-if="modalLetter" class="modal-backdrop" @click.self="modalLetter = false">
        <div class="modal">
          <p class="modal-title"><Edit2 :size="14" /> Assigner une lettre</p>
          <div class="field"><label>Nouvelle lettre (A-Z)</label>
            <input v-model="newLetter" class="inp" maxlength="1" placeholder="D" style="text-transform:uppercase" />
          </div>
          <div class="modal-actions">
            <NButton variant="ghost" @click="modalLetter = false">Annuler</NButton>
            <NButton variant="primary" :loading="opLoading" :disabled="!newLetter" @click="doAssignLetter">Assigner</NButton>
          </div>
        </div>
      </div>

      <!-- ══ MODAL CRÉER ══ -->
      <div v-if="modalCreate" class="modal-backdrop" @click.self="modalCreate = false">
        <div class="modal">
          <p class="modal-title"><Plus :size="14" /> Créer une partition</p>
          <p class="modal-info">Disque {{ targetPart?.disk_index }} — {{ formatGb(targetPart?.size_gb ?? 0) }} disponibles. Format NTFS automatique.</p>
          <div class="field"><label>Taille (Mo, vide = tout l'espace)</label>
            <input v-model.number="newSizeMb" type="number" class="inp" min="100" placeholder="Laisser vide pour maximum" />
          </div>
          <div class="modal-actions">
            <NButton variant="ghost" @click="modalCreate = false">Annuler</NButton>
            <NButton variant="primary" :loading="opLoading" @click="doCreate">Créer</NButton>
          </div>
        </div>
      </div>

      <!-- ══ MODAL SUPPRIMER ══ -->
      <div v-if="modalDelete" class="modal-backdrop" @click.self="modalDelete = false">
        <div class="modal">
          <p class="modal-title" style="color:var(--danger)"><Trash2 :size="14" /> Supprimer la partition</p>
          <p class="modal-target">{{ describePart(targetPart) }}</p>
          <p class="modal-warn">⚠ <strong>Action irréversible.</strong> Toutes les données sur {{ targetPart?.letter || `partition ${targetPart?.part_index}` }} seront perdues.</p>
          <div class="field"><label>Tapez <code>SUPPRIMER</code> pour confirmer</label>
            <input v-model="confirmTxt" class="inp" placeholder="SUPPRIMER" />
          </div>
          <div class="modal-actions">
            <NButton variant="ghost" @click="modalDelete = false">Annuler</NButton>
            <NButton variant="primary" style="background:var(--danger)" :loading="opLoading" :disabled="confirmTxt !== 'SUPPRIMER'" @click="doDelete">Supprimer</NButton>
          </div>
        </div>
      </div>

      <!-- ══ MODAL INITIALISER ══ -->
      <div v-if="modalInit" class="modal-backdrop" @click.self="modalInit = false">
        <div class="modal">
          <p class="modal-title" style="color:var(--warning)"><RotateCcw :size="14" /> Initialiser le disque {{ targetPart?.disk_index }}</p>
          <p class="modal-target">Disque {{ targetPart?.disk_index }} — {{ targetPart?.disk_label || "sans nom" }}{{ targetPart && diskKind(targetPart.disk_index) ? ` (${diskKind(targetPart.disk_index)})` : "" }}</p>
          <p class="modal-warn">⚠ N'est possible que sur un disque vierge (non initialisé). NiTriTe refuse d'initialiser un disque qui contient déjà des partitions ou le disque de Windows.</p>
          <div class="field"><label>Table de partitions</label>
            <select v-model="initStyle" class="sel">
              <option value="GPT">GPT (recommandé — UEFI)</option>
              <option value="MBR">MBR (ancien BIOS)</option>
            </select>
          </div>
          <div class="field"><label>Tapez <code>INITIALISER</code> pour confirmer</label>
            <input v-model="confirmTxt" class="inp" placeholder="INITIALISER" />
          </div>
          <div class="modal-actions">
            <NButton variant="ghost" @click="modalInit = false">Annuler</NButton>
            <NButton variant="primary" style="background:var(--warning);color:#000" :loading="opLoading" :disabled="confirmTxt !== 'INITIALISER'" @click="doInit">Initialiser</NButton>
          </div>
        </div>
      </div>
      <!-- ══ MODAL RESIZE ══ -->
      <div v-if="modalResize" class="modal-backdrop" @click.self="modalResize = false">
        <div class="modal">
          <p class="modal-title"><Maximize2 :size="14" /> Redimensionner {{ targetPart?.letter }}</p>
          <p class="modal-target">{{ describePart(targetPart) }}</p>
          <div v-if="resizeLimits" class="resize-info">
            <span>Min : {{ Math.round(resizeLimits.min_bytes / 1_048_576) }} Mo</span>
            <span>Actuel : {{ Math.round(resizeLimits.current_bytes / 1_048_576) }} Mo</span>
            <span>Max : {{ Math.round(resizeLimits.max_bytes / 1_048_576) }} Mo</span>
          </div>
          <div v-if="resizeLimits" class="field">
            <label>Nouvelle taille (Mo)</label>
            <input
              v-model.number="resizeSizeMb" type="range"
              :min="Math.ceil(resizeLimits.min_bytes / 1_048_576)"
              :max="Math.floor(resizeLimits.max_bytes / 1_048_576)"
              step="100" class="range-slider"
            />
            <div class="range-val">{{ resizeSizeMb.toLocaleString() }} Mo ({{ (resizeSizeMb / 1024).toFixed(1) }} Go)</div>
          </div>
          <p class="modal-info">NTFS uniquement. L'opération préserve les données si vous réduisez sans dépasser l'espace utilisé.</p>
          <div class="modal-actions">
            <NButton variant="ghost" @click="modalResize = false">Annuler</NButton>
            <NButton variant="primary" :loading="opLoading" :disabled="!resizeLimits" @click="doResize">Appliquer</NButton>
          </div>
        </div>
      </div>

      <!-- ══ MODAL MBR ══ -->
      <div v-if="modalMbr" class="modal-backdrop" @click.self="modalMbr = false">
        <div class="modal">
          <p class="modal-title" :style="{ color: mbrMode === 'restore' ? 'var(--warning)' : 'var(--accent-primary)' }">
            <component :is="mbrMode === 'backup' ? Download : Upload" :size="14" />
            {{ mbrMode === 'backup' ? `Sauvegarder MBR — Disque ${mbrDiskIndex}` : `Restaurer MBR — Disque ${mbrDiskIndex}` }}
          </p>
          <p v-if="mbrMode === 'restore'" class="modal-warn">⚠ <strong>Opération critique.</strong> Restaurer un MBR incorrect peut rendre le disque non-démarrable. Confirmez que le fichier correspond bien à ce disque.</p>
          <div class="field">
            <label>{{ mbrMode === 'backup' ? 'Fichier de destination (.bin)' : 'Fichier MBR source (.bin)' }}</label>
            <input v-if="mbrMode === 'backup'" v-model="mbrOutputPath" class="inp" placeholder="C:\NiTriTe\MBR_backup.bin" />
            <input v-else v-model="mbrRestorePath" class="inp" placeholder="C:\NiTriTe\MBR_backup_disk0.bin" />
          </div>
          <div v-if="mbrMode === 'restore'" class="field"><label>Tapez <code>RESTAURER</code> pour confirmer</label>
            <input v-model="confirmTxt" class="inp" placeholder="RESTAURER" />
          </div>
          <div class="modal-actions">
            <NButton variant="ghost" @click="modalMbr = false">Annuler</NButton>
            <NButton variant="primary" :style="mbrMode === 'restore' ? { background: 'var(--warning)', color: '#000' } : undefined" :loading="opLoading" :disabled="mbrMode === 'restore' && confirmTxt !== 'RESTAURER'" @click="doMbrOp">
              {{ mbrMode === 'backup' ? 'Sauvegarder' : 'Restaurer' }}
            </NButton>
          </div>
        </div>
      </div>
    </Teleport>
  </div>
</template>

<style scoped>
.partition-mgr { display: flex; flex-direction: column; gap: 12px; }

.admin-banner {
  display: flex; gap: 8px; align-items: flex-start; padding: 10px 14px;
  background: color-mix(in srgb, var(--info) 10%, transparent);
  color: var(--info); border: 1px solid color-mix(in srgb, var(--info) 35%, transparent);
  border-radius: var(--radius-md); font-size: 12px; line-height: 1.5;
}
.toolbar { display: flex; align-items: center; gap: 8px; }
.loading-state { display: flex; align-items: center; gap: 10px; padding: 20px; font-size: 13px; color: var(--text-muted); }
.empty-small { padding: 14px; text-align: center; font-size: 12px; color: var(--text-muted); }
.section-label { font-size: 11px; font-weight: 700; text-transform: uppercase; letter-spacing: .06em; color: var(--text-muted); }

/* SMART cards */
.smart-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(280px, 1fr)); gap: 10px; }
.smart-card { background: var(--bg-secondary); border: 1px solid var(--border); border-radius: var(--radius-lg); padding: 12px 14px; display: flex; flex-direction: column; gap: 10px; transition: border-color 0.15s; }
.smart-card:hover { border-color: var(--text-muted); }
.smart-header { display: flex; align-items: center; gap: 10px; }
.smart-icon { width: 36px; height: 36px; border-radius: var(--radius-md); display: flex; align-items: center; justify-content: center; flex-shrink: 0; }
.smart-info { flex: 1; display: flex; flex-direction: column; gap: 2px; overflow: hidden; }
.smart-name { font-size: 12px; font-weight: 700; color: var(--text-primary); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.smart-serial { font-size: 10px; color: var(--text-muted); font-family: monospace; }
.smart-stats { display: flex; flex-wrap: wrap; gap: 8px; }
.smart-stat { display: flex; flex-direction: column; gap: 2px; background: var(--bg-tertiary); padding: 5px 8px; border-radius: var(--radius-sm); min-width: 70px; }
.smart-stat.warn .stat-val { color: var(--warning); }
.stat-label { font-size: 10px; color: var(--text-muted); display: flex; align-items: center; gap: 3px; }
.stat-val { font-size: 12px; font-weight: 600; color: var(--text-primary); font-family: monospace; }

/* Partition groups */
.disk-groups { display: flex; flex-direction: column; gap: 12px; }
.disk-group { border: 1px solid var(--border); border-radius: var(--radius-lg); overflow: hidden; }
.disk-group-header {
  display: flex; align-items: center; gap: 8px; padding: 8px 14px;
  background: var(--bg-tertiary); font-size: 12px; font-weight: 700; color: var(--text-primary);
}
.parts-table { overflow-x: auto; }
.part-row {
  display: grid;
  /* Dernière colonne à largeur fixe : en « auto », chaque ligne calculait
     sa propre largeur d'actions et toutes les colonnes se décalaient par
     rapport à l'en-tête. */
  grid-template-columns: 50px minmax(120px, 1fr) 80px 130px 55px 80px 85px 190px;
  min-width: 860px;
  align-items: center; gap: 8px; padding: 7px 14px;
  border-top: 1px solid var(--border); font-size: 12px;
}
.part-row.hdr {
  background: var(--bg-tertiary); font-size: 10px; font-weight: 700;
  color: var(--text-muted); text-transform: uppercase; letter-spacing: .05em;
}
.part-row.is-system { background: color-mix(in srgb, var(--danger) 4%, transparent); }
.part-row.is-unalloc { background: color-mix(in srgb, var(--text-muted) 4%, transparent); opacity: .85; }
.part-letter { font-family: monospace; font-weight: 700; color: var(--accent-primary); }
.part-name { display: flex; align-items: center; gap: 5px; color: var(--text-primary); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.part-size, .part-free { font-family: monospace; color: var(--text-secondary); }
.part-free { display: flex; align-items: center; gap: 6px; }
.mini-bar { width: 36px; height: 4px; background: var(--bg-elevated); border-radius: 99px; overflow: hidden; flex-shrink: 0; }
.mini-fill { height: 100%; border-radius: 99px; transition: width 0.4s; }
.part-fs { color: var(--text-muted); font-family: monospace; font-size: 11px; }
.part-type { font-size: 11px; font-weight: 600; }
.part-health { }
.part-actions { display: flex; gap: 4px; flex-shrink: 0; justify-content: flex-end; }
.part-row.hdr > span:last-child { text-align: right; }
.badge-mini { font-size: 9px; font-weight: 700; padding: 1px 4px; border-radius: 3px; }
.badge-mini.boot { background: var(--warning-muted); color: var(--warning); }
.badge-mini.sys  { background: var(--danger-muted);  color: var(--danger); }

/* Modals */
.modal-backdrop {
  position: fixed; inset: 0; background: rgba(0,0,0,.55); backdrop-filter: blur(4px);
  display: flex; align-items: center; justify-content: center; z-index: 9999;
}
.modal {
  background: var(--bg-secondary); border: 1px solid var(--border); border-radius: var(--radius-xl);
  padding: 22px 24px; min-width: 380px; max-width: 480px; display: flex; flex-direction: column; gap: 14px;
  box-shadow: 0 20px 60px rgba(0,0,0,.4);
}
.modal-title { font-size: 15px; font-weight: 800; color: var(--text-primary); display: flex; align-items: center; gap: 8px; }
.modal-warn { font-size: 12px; color: var(--warning); background: var(--warning-muted); padding: 8px 12px; border-radius: var(--radius-md); border-left: 3px solid var(--warning); line-height: 1.5; }
.modal-info { font-size: 12px; color: var(--text-secondary); }
.field { display: flex; flex-direction: column; gap: 6px; }
.field label { font-size: 11px; font-weight: 700; color: var(--text-muted); text-transform: uppercase; }
.inp, .sel {
  padding: 8px 10px; border: 1px solid var(--border); border-radius: var(--radius-md);
  background: var(--bg-tertiary); color: var(--text-primary); font-family: inherit; font-size: 13px;
  outline: none; transition: border-color 0.15s;
}
.inp:focus, .sel:focus { border-color: var(--accent-primary); }
code { font-family: monospace; background: var(--bg-tertiary); padding: 1px 5px; border-radius: 3px; }
.modal-actions { display: flex; justify-content: flex-end; gap: 8px; padding-top: 4px; }

/* Disk header actions */
.disk-header-actions { display: flex; gap: 4px; align-items: center; margin-left: auto; flex-wrap: wrap; }

/* Lost partitions */
.lost-list { display: flex; flex-direction: column; gap: 6px; }
.lost-note { margin: 0 0 6px; font-size: 12px; line-height: 1.5; color: var(--text-secondary); }
.modal-target { margin: 0; padding: 8px 12px; border-radius: var(--radius-md); background: var(--bg-tertiary); font-size: 12px; font-weight: 600; line-height: 1.5; color: var(--text-primary); overflow-wrap: anywhere; }
.surface-result { margin-top: 10px; padding: 10px 14px; border-radius: var(--radius-md); border: 1px solid var(--border); font-size: 12px; line-height: 1.6; color: var(--text-secondary); }
.surface-result.ok { border-color: var(--success); }
.surface-result.bad { border-color: var(--danger); color: var(--danger); }
.surface-result.partial { border-color: var(--warning); }
.lost-item { display: flex; align-items: center; gap: 10px; background: color-mix(in srgb, var(--warning) 6%, transparent); border: 1px solid color-mix(in srgb, var(--warning) 25%, transparent); border-radius: var(--radius-md); padding: 10px 14px; }
.lost-info { flex: 1; display: flex; flex-direction: column; gap: 3px; }
.lost-desc { font-size: 13px; font-weight: 600; color: var(--text-primary); }
.lost-meta { font-size: 11px; color: var(--text-muted); font-family: monospace; }

/* Resize slider */
.resize-info { display: flex; gap: 16px; font-size: 11px; color: var(--text-muted); background: var(--bg-tertiary); padding: 8px 12px; border-radius: var(--radius-md); }
.range-slider { width: 100%; accent-color: var(--accent-primary); }
.range-val { text-align: center; font-size: 14px; font-weight: 700; color: var(--accent-primary); font-family: monospace; }
</style>
