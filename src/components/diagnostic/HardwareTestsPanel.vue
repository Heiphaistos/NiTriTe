<script setup lang="ts">
/** Tests matériel manuels : écran, clavier, souris, haut-parleurs, micro, webcam. Rien n'est installé ni modifié sur le PC. */
import { computed, onBeforeUnmount, reactive, ref } from "vue";
import NButton from "@/components/ui/NButton.vue";
import NBadge from "@/components/ui/NBadge.vue";
import { Camera, Download, Keyboard, Mic, Monitor, Mouse, RotateCcw, Square, Volume2 } from "lucide-vue-next";
import { saveTextFile } from "@/utils/saveReport";
import { useNotificationStore } from "@/stores/notifications";
import { KEY_ROWS, SCREEN_STEPS, STATE_LABEL, freshEntries, keyLabel, keyboardSummary, reportText, type TestState } from "@/utils/hardwareTestFormat";

const notify = useNotificationStore();
const entries = reactive(freshEntries());
const entry = (id: string) => entries.find((e) => e.id === id)!;
const variant = (s: TestState) => (s === "ok" ? "success" : s === "fault" ? "danger" : "neutral");
function mark(id: string, state: TestState) { entry(id).state = state; }

// ── Écran ──
const screenStep = ref(-1);
const screenEl = ref<HTMLElement | null>(null);
async function startScreen() {
  screenStep.value = 0;
  await Promise.resolve();
  try { await screenEl.value?.requestFullscreen?.(); } catch { /* le test reste utilisable dans la fenêtre agrandie */ }
  screenEl.value?.focus();
}
function nextScreen() {
  if (screenStep.value + 1 >= SCREEN_STEPS.length) stopScreen();
  else screenStep.value += 1;
}
function stopScreen() {
  screenStep.value = -1;
  if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
}

// ── Clavier ──
const keyboardOn = ref(false);
const pressed = ref<Set<string>>(new Set());
const produced = reactive<Record<string, string>>({});
const others = ref<string[]>([]);
const kb = computed(() => keyboardSummary(pressed.value));
function onKey(e: KeyboardEvent) {
  e.preventDefault();
  e.stopPropagation();
  const next = new Set(pressed.value);
  next.add(e.code);
  pressed.value = next;
  if (e.key.length === 1) produced[e.code] = e.key;
  if (!KEY_ROWS.some((r) => r.includes(e.code)) && !others.value.includes(e.code)) others.value = [...others.value, e.code];
  entry("keyboard").detail = `${kb.value.tested} touches vues sur ${kb.value.total}${others.value.length ? ` (+ ${others.value.length} hors clavier de référence)` : ""}`;
}
function toggleKeyboard() {
  keyboardOn.value = !keyboardOn.value;
  if (keyboardOn.value) window.addEventListener("keydown", onKey, true);
  else window.removeEventListener("keydown", onKey, true);
}
function resetKeyboard() { pressed.value = new Set(); others.value = []; entry("keyboard").detail = ""; }

// ── Souris ──
const mouse = reactive({ left: false, right: false, middle: false, wheelUp: false, wheelDown: false, double: false });
function onMouseDown(e: MouseEvent) {
  if (e.button === 0) mouse.left = true;
  if (e.button === 1) mouse.middle = true;
  if (e.button === 2) mouse.right = true;
  e.preventDefault();
}
function onWheel(e: WheelEvent) { if (e.deltaY < 0) mouse.wheelUp = true; else if (e.deltaY > 0) mouse.wheelDown = true; e.preventDefault(); }

// ── Son ──
let audio: AudioContext | null = null;
const playing = ref("");
function tone(side: "gauche" | "droite" | "les deux") {
  audio ??= new AudioContext();
  const osc = audio.createOscillator();
  const gain = audio.createGain();
  const pan = audio.createStereoPanner();
  osc.frequency.value = 440;
  gain.gain.value = 0.15;
  pan.pan.value = side === "gauche" ? -1 : side === "droite" ? 1 : 0;
  osc.connect(gain).connect(pan).connect(audio.destination);
  osc.start();
  playing.value = side;
  osc.stop(audio.currentTime + 1.2);
  osc.onended = () => { if (playing.value === side) playing.value = ""; };
}

// ── Micro ──
const micLevel = ref(0);
const micPeak = ref(0);
const micOn = ref(false);
const micError = ref("");
let micStream: MediaStream | null = null;
let micTimer = 0;
async function toggleMic() {
  if (micOn.value) return stopMic();
  micError.value = "";
  try {
    micStream = await navigator.mediaDevices.getUserMedia({ audio: true });
    audio ??= new AudioContext();
    const analyser = audio.createAnalyser();
    analyser.fftSize = 1024;
    audio.createMediaStreamSource(micStream).connect(analyser);
    const data = new Uint8Array(analyser.fftSize);
    micOn.value = true;
    micPeak.value = 0;
    micTimer = window.setInterval(() => {
      analyser.getByteTimeDomainData(data);
      let max = 0;
      for (const v of data) max = Math.max(max, Math.abs(v - 128));
      micLevel.value = Math.round((max / 128) * 100);
      micPeak.value = Math.max(micPeak.value, micLevel.value);
      entry("microphone").detail = `Niveau maximal capté : ${micPeak.value} %`;
    }, 80);
  } catch (e) {
    micError.value = `Micro inaccessible : ${String(e)}`;
  }
}
function stopMic() {
  window.clearInterval(micTimer);
  micStream?.getTracks().forEach((t) => t.stop());
  micStream = null;
  micOn.value = false;
  micLevel.value = 0;
}

// ── Webcam ──
const camOn = ref(false);
const camError = ref("");
const camInfo = ref("");
const video = ref<HTMLVideoElement | null>(null);
let camStream: MediaStream | null = null;
async function toggleCam() {
  if (camOn.value) return stopCam();
  camError.value = "";
  try {
    camStream = await navigator.mediaDevices.getUserMedia({ video: true });
    camOn.value = true;
    await Promise.resolve();
    if (video.value) {
      video.value.srcObject = camStream;
      await video.value.play().catch(() => {});
    }
    const s = camStream.getVideoTracks()[0]?.getSettings();
    camInfo.value = s?.width && s?.height ? `${camStream.getVideoTracks()[0].label || "Webcam"} — ${s.width} × ${s.height}${s.frameRate ? ` à ${Math.round(s.frameRate)} images/s` : ""}` : "";
    entry("webcam").detail = camInfo.value;
  } catch (e) {
    camError.value = `Webcam inaccessible : ${String(e)}`;
  }
}
function stopCam() {
  camStream?.getTracks().forEach((t) => t.stop());
  camStream = null;
  camOn.value = false;
}

async function exportReport() {
  try {
    await saveTextFile(`tests-materiel-${new Date().toISOString().slice(0, 10)}.txt`, reportText(entries, "", new Date().toLocaleString("fr-FR")), "txt");
  } catch (e) {
    notify.error("Export impossible", String(e));
  }
}

onBeforeUnmount(() => {
  window.removeEventListener("keydown", onKey, true);
  stopMic();
  stopCam();
  audio?.close().catch(() => {});
});
</script>

<template>
  <div class="ht">
    <p class="ht-intro">
      Tests à faire à la main, résultat constaté par le technicien. Les essais restent dans NiTriTe : rien n'est installé ni enregistré sur le PC.
      <NButton variant="ghost" size="sm" @click="exportReport"><Download :size="13" /> Compte rendu (TXT)</NButton>
    </p>

    <!-- Écran -->
    <section class="ht-card">
      <header><Monitor :size="16" /><h4>Écran</h4><NBadge :variant="variant(entry('screen').state)">{{ STATE_LABEL[entry('screen').state] }}</NBadge></header>
      <p>Affiche des couleurs unies en plein écran. Cherchez un point d'une autre couleur (pixel mort ou bloqué), des taches ou des bandes. Clic ou Espace : couleur suivante. Échap : quitter.</p>
      <div class="ht-actions">
        <NButton variant="secondary" size="sm" @click="startScreen">Lancer le test d'écran</NButton>
        <NButton variant="ghost" size="sm" @click="mark('screen', 'ok')">Bon</NButton>
        <NButton variant="ghost" size="sm" @click="mark('screen', 'fault')">Défaut</NButton>
        <input v-model="entry('screen').note" class="ht-note" placeholder="Remarque (ex. pixel mort en haut à droite)" />
      </div>
      <div
        v-if="screenStep >= 0" ref="screenEl" class="ht-screen" tabindex="0" :style="{ background: SCREEN_STEPS[screenStep].css }"
        @click="nextScreen" @keydown.space.prevent="nextScreen" @keydown.esc.prevent="stopScreen"
      >
        <span class="ht-screen-label">{{ screenStep + 1 }} / {{ SCREEN_STEPS.length }} — {{ SCREEN_STEPS[screenStep].name }}</span>
      </div>
    </section>

    <!-- Clavier -->
    <section class="ht-card">
      <header><Keyboard :size="16" /><h4>Clavier</h4><NBadge :variant="variant(entry('keyboard').state)">{{ STATE_LABEL[entry('keyboard').state] }}</NBadge></header>
      <p>Appuyez sur chaque touche : elle s'allume quand le PC la reçoit. Pendant le test, les touches n'agissent plus sur NiTriTe.</p>
      <div class="ht-actions">
        <NButton :variant="keyboardOn ? 'danger' : 'secondary'" size="sm" @click="toggleKeyboard">
          <Square v-if="keyboardOn" :size="13" /> {{ keyboardOn ? "Arrêter le test clavier" : "Lancer le test clavier" }}
        </NButton>
        <NButton variant="ghost" size="sm" @click="resetKeyboard"><RotateCcw :size="13" /> Remettre à zéro</NButton>
        <span class="ht-muted">{{ kb.tested }} / {{ kb.total }} touches vues</span>
        <NButton variant="ghost" size="sm" @click="mark('keyboard', 'ok')">Bon</NButton>
        <NButton variant="ghost" size="sm" @click="mark('keyboard', 'fault')">Défaut</NButton>
        <input v-model="entry('keyboard').note" class="ht-note" placeholder="Remarque (ex. touche E ne répond pas)" />
      </div>
      <div class="ht-keys" :class="{ live: keyboardOn }">
        <div v-for="(row, i) in KEY_ROWS" :key="i" class="ht-key-row">
          <span v-for="code in row" :key="code" class="ht-key" :class="{ on: pressed.has(code), wide: code === 'Space' }">{{ keyLabel(code, produced[code]) }}</span>
        </div>
      </div>
      <p v-if="others.length" class="ht-muted">Autres touches reçues : {{ others.join(", ") }}</p>
    </section>

    <!-- Souris -->
    <section class="ht-card">
      <header><Mouse :size="16" /><h4>Souris / pavé tactile</h4><NBadge :variant="variant(entry('mouse').state)">{{ STATE_LABEL[entry('mouse').state] }}</NBadge></header>
      <div class="ht-mouse" @mousedown="onMouseDown" @contextmenu.prevent @wheel="onWheel" @dblclick="mouse.double = true">
        Cliquez ici avec chaque bouton, faites tourner la molette dans les deux sens, puis double-cliquez.
        <div class="ht-chips">
          <span class="ht-chip" :class="{ on: mouse.left }">Clic gauche</span>
          <span class="ht-chip" :class="{ on: mouse.right }">Clic droit</span>
          <span class="ht-chip" :class="{ on: mouse.middle }">Clic molette</span>
          <span class="ht-chip" :class="{ on: mouse.wheelUp }">Molette ↑</span>
          <span class="ht-chip" :class="{ on: mouse.wheelDown }">Molette ↓</span>
          <span class="ht-chip" :class="{ on: mouse.double }">Double-clic</span>
        </div>
      </div>
      <div class="ht-actions">
        <NButton variant="ghost" size="sm" @click="mark('mouse', 'ok')">Bon</NButton>
        <NButton variant="ghost" size="sm" @click="mark('mouse', 'fault')">Défaut</NButton>
        <input v-model="entry('mouse').note" class="ht-note" placeholder="Remarque" />
      </div>
    </section>

    <!-- Haut-parleurs -->
    <section class="ht-card">
      <header><Volume2 :size="16" /><h4>Haut-parleurs</h4><NBadge :variant="variant(entry('speakers').state)">{{ STATE_LABEL[entry('speakers').state] }}</NBadge></header>
      <p>Joue un son d'une seconde d'un seul côté : vérifiez que chaque haut-parleur sonne, sans grésillement.</p>
      <div class="ht-actions">
        <NButton variant="secondary" size="sm" :disabled="!!playing" @click="tone('gauche')">Gauche</NButton>
        <NButton variant="secondary" size="sm" :disabled="!!playing" @click="tone('droite')">Droite</NButton>
        <NButton variant="secondary" size="sm" :disabled="!!playing" @click="tone('les deux')">Les deux</NButton>
        <span v-if="playing" class="ht-muted">Lecture : {{ playing }}…</span>
        <NButton variant="ghost" size="sm" @click="mark('speakers', 'ok')">Bon</NButton>
        <NButton variant="ghost" size="sm" @click="mark('speakers', 'fault')">Défaut</NButton>
        <input v-model="entry('speakers').note" class="ht-note" placeholder="Remarque" />
      </div>
    </section>

    <!-- Micro -->
    <section class="ht-card">
      <header><Mic :size="16" /><h4>Microphone</h4><NBadge :variant="variant(entry('microphone').state)">{{ STATE_LABEL[entry('microphone').state] }}</NBadge></header>
      <p>Parlez : la barre doit bouger. Rien n'est enregistré.</p>
      <div class="ht-actions">
        <NButton :variant="micOn ? 'danger' : 'secondary'" size="sm" @click="toggleMic">{{ micOn ? "Arrêter" : "Écouter le micro" }}</NButton>
        <div class="ht-meter" aria-label="Niveau du micro"><div :style="{ width: micLevel + '%' }"></div></div>
        <span class="ht-muted">max {{ micPeak }} %</span>
        <NButton variant="ghost" size="sm" @click="mark('microphone', 'ok')">Bon</NButton>
        <NButton variant="ghost" size="sm" @click="mark('microphone', 'fault')">Défaut</NButton>
        <input v-model="entry('microphone').note" class="ht-note" placeholder="Remarque" />
      </div>
      <p v-if="micError" class="ht-error">{{ micError }}</p>
    </section>

    <!-- Webcam -->
    <section class="ht-card">
      <header><Camera :size="16" /><h4>Webcam</h4><NBadge :variant="variant(entry('webcam').state)">{{ STATE_LABEL[entry('webcam').state] }}</NBadge></header>
      <p>Affiche l'image en direct. Rien n'est enregistré.</p>
      <div class="ht-actions">
        <NButton :variant="camOn ? 'danger' : 'secondary'" size="sm" @click="toggleCam">{{ camOn ? "Arrêter" : "Afficher la webcam" }}</NButton>
        <span v-if="camInfo" class="ht-muted">{{ camInfo }}</span>
        <NButton variant="ghost" size="sm" @click="mark('webcam', 'ok')">Bon</NButton>
        <NButton variant="ghost" size="sm" @click="mark('webcam', 'fault')">Défaut</NButton>
        <input v-model="entry('webcam').note" class="ht-note" placeholder="Remarque" />
      </div>
      <video v-show="camOn" ref="video" class="ht-video" muted playsinline></video>
      <p v-if="camError" class="ht-error">{{ camError }}</p>
    </section>
  </div>
</template>

<style scoped>
.ht { display: flex; flex-direction: column; gap: 12px; }
.ht-intro { display: flex; flex-wrap: wrap; gap: 10px; align-items: center; justify-content: space-between; font-size: 13px; color: var(--text-secondary); margin: 0; }
.ht-card { border: 1px solid var(--border); border-radius: 10px; padding: 12px 14px; display: flex; flex-direction: column; gap: 8px; }
.ht-card header { display: flex; align-items: center; gap: 8px; }
.ht-card h4 { margin: 0; font-size: 14px; flex: 1; }
.ht-card p { margin: 0; font-size: 13px; color: var(--text-secondary); line-height: 1.45; }
.ht-actions { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
.ht-note { flex: 1 1 220px; min-width: 0; padding: 6px 9px; border-radius: 7px; border: 1px solid var(--border); background: var(--bg-secondary); color: var(--text-primary); font-size: 12px; }
.ht-muted { font-size: 12px; color: var(--text-muted); }
.ht-error { color: var(--danger) !important; overflow-wrap: anywhere; }
.ht-screen { position: fixed; inset: 0; z-index: 99999; cursor: pointer; outline: none; }
.ht-screen-label { position: absolute; left: 12px; bottom: 10px; font-size: 12px; padding: 3px 8px; border-radius: 6px; background: rgba(0, 0, 0, .55); color: #fff; opacity: .7; }
.ht-keys { display: flex; flex-direction: column; gap: 4px; overflow-x: auto; padding: 6px; border-radius: 8px; border: 1px dashed transparent; }
.ht-keys.live { border-color: var(--accent, var(--info)); }
.ht-key-row { display: flex; gap: 4px; }
.ht-key { min-width: 38px; padding: 6px 5px; text-align: center; font-size: 11px; border-radius: 6px; border: 1px solid var(--border); background: var(--bg-secondary); color: var(--text-secondary); white-space: nowrap; }
.ht-key.wide { min-width: 180px; }
.ht-key.on { background: var(--success-muted); color: var(--success); border-color: color-mix(in srgb, var(--success) 45%, transparent); font-weight: 600; }
.ht-mouse { padding: 18px 12px; border: 1px dashed var(--border); border-radius: 8px; font-size: 13px; color: var(--text-secondary); text-align: center; user-select: none; }
.ht-chips { display: flex; flex-wrap: wrap; gap: 6px; justify-content: center; margin-top: 10px; }
.ht-chip { font-size: 12px; padding: 3px 9px; border-radius: 999px; border: 1px solid var(--border); color: var(--text-muted); }
.ht-chip.on { background: var(--success-muted); color: var(--success); border-color: color-mix(in srgb, var(--success) 45%, transparent); }
.ht-meter { width: 180px; height: 10px; border-radius: 999px; background: var(--bg-tertiary); overflow: hidden; border: 1px solid var(--border); }
.ht-meter div { height: 100%; background: var(--success); transition: width .08s linear; }
.ht-video { width: 100%; max-width: 420px; border-radius: 8px; background: #000; }
</style>
