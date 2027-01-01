<script setup lang="ts">
import { ref, computed, onMounted } from "vue";
import { invokeRaw } from "@/utils/invoke";
import { Users, RefreshCw, UserPlus, Trash2 } from "lucide-vue-next";
import NButton from "@/components/ui/NButton.vue";
import { useNotificationStore } from "@/stores/notifications";

interface User { name: string; full_name: string; comment: string; disabled: boolean; locked: boolean; password_not_required: boolean; password_cant_change: boolean; password_never_expires: boolean; is_admin: boolean; is_guest: boolean; hidden_on_logon: boolean }

const notify = useNotificationStore();
const users = ref<User[]>([]);
const sel = ref("");
const busy = ref(false);
const draft = ref<User | null>(null);
const fullName = ref("");
const kind = ref("standard");
const newPw = ref("");
const newName = ref(""); const newUserPw = ref(""); const newAdmin = ref(false);
const delConfirm = ref("");

const current = computed(() => users.value.find((u) => u.name === sel.value));
const msg = (e: unknown) => String(e).slice(0, 200);

async function load() {
  try { users.value = await invokeRaw<User[]>("um_list_users"); } catch (e) { notify.error("Comptes", msg(e)); }
  pick(sel.value);
}
function pick(n: string) {
  sel.value = n;
  const u = users.value.find((x) => x.name === n);
  draft.value = u ? { ...u } : null;
  fullName.value = u?.full_name ?? "";
  kind.value = u?.is_admin ? "admin" : u?.is_guest ? "guest" : "standard";
  newPw.value = ""; delConfirm.value = "";
}
async function act(label: string, fn: () => Promise<unknown>) {
  busy.value = true;
  try { await fn(); notify.success(label, "Fait"); } catch (e) { notify.error(label, msg(e)); }
  busy.value = false; await load();
}
const save = () => act("Compte modifié", async () => {
  const d = draft.value!, u = current.value!;
  await invokeRaw("um_set_flags", { name: u.name, disabled: d.disabled, notRequired: d.password_not_required, cantChange: d.password_cant_change, neverExpires: d.password_never_expires, clearLock: u.locked && !d.locked });
  if (fullName.value !== u.full_name) await invokeRaw("um_set_full_name", { name: u.name, full: fullName.value });
  if (kind.value !== (u.is_admin ? "admin" : u.is_guest ? "guest" : "standard")) await invokeRaw("um_set_privilege", { name: u.name, kind: kind.value });
  if (d.hidden_on_logon !== u.hidden_on_logon) await invokeRaw("um_hide_on_logon", { name: u.name, hide: d.hidden_on_logon });
});
const setPw = () => act("Mot de passe", () => invokeRaw("um_set_password", { name: sel.value, password: newPw.value }));
const create = () => act("Compte créé", async () => { await invokeRaw("um_create_user", { name: newName.value, password: newUserPw.value, admin: newAdmin.value }); newName.value = ""; newUserPw.value = ""; });
const remove = () => act("Compte supprimé", async () => { await invokeRaw("um_delete_user", { name: sel.value }); sel.value = ""; });
onMounted(load);
</script>

<template>
  <div>
    <div class="info-banner"><Users :size="14" /><div><strong>Comptes locaux</strong> — Droits, état, mot de passe, création et suppression. Nitrite doit tourner en administrateur. La suppression d'un compte ne supprime pas ses fichiers.</div></div>
    <div class="toolbar">
      <select :value="sel" class="drive-select-sm" :disabled="busy" @change="pick(($event.target as HTMLSelectElement).value)">
        <option value="" disabled>— compte —</option>
        <option v-for="u in users" :key="u.name" :value="u.name">{{ u.name }}{{ u.is_admin ? " (admin)" : "" }}{{ u.disabled ? " (désactivé)" : "" }}</option>
      </select>
      <NButton variant="ghost" size="sm" @click="load"><RefreshCw :size="13" /> Actualiser</NButton>
    </div>
    <div v-if="draft" class="opts">
      <label>Nom affiché <input v-model="fullName" :disabled="busy"></label>
      <label>Type
        <select v-model="kind" :disabled="busy"><option value="admin">Administrateur</option><option value="standard">Utilisateur standard</option><option value="guest">Invité</option></select>
      </label>
      <label><input type="checkbox" v-model="draft.disabled" :disabled="busy"> Compte désactivé</label>
      <label v-if="current?.locked"><input type="checkbox" :checked="!draft.locked" @change="draft!.locked = !($event.target as HTMLInputElement).checked"> Déverrouiller le compte</label>
      <label><input type="checkbox" v-model="draft.password_not_required" :disabled="busy"> Mot de passe non requis</label>
      <label><input type="checkbox" v-model="draft.password_cant_change" :disabled="busy"> L'utilisateur ne peut pas changer son mot de passe</label>
      <label><input type="checkbox" v-model="draft.password_never_expires" :disabled="busy"> Le mot de passe n'expire jamais</label>
      <label><input type="checkbox" v-model="draft.hidden_on_logon" :disabled="busy"> Masquer sur l'écran de connexion</label>
      <NButton variant="primary" size="sm" :loading="busy" @click="save">Enregistrer</NButton>
      <hr>
      <label>Nouveau mot de passe <input type="password" v-model="newPw" autocomplete="new-password" :disabled="busy"></label>
      <p class="hint-note">⚠ Réinitialiser un mot de passe fait perdre au compte ses fichiers chiffrés (EFS), certificats personnels et mots de passe enregistrés. Vide = supprime le mot de passe.</p>
      <NButton variant="ghost" size="sm" :disabled="busy" @click="setPw">Définir le mot de passe</NButton>
      <hr>
      <label>Taper « {{ sel }} » pour autoriser la suppression <input v-model="delConfirm" :disabled="busy"></label>
      <NButton variant="ghost" size="sm" :disabled="busy || delConfirm !== sel" @click="remove"><Trash2 :size="13" /> Supprimer ce compte</NButton>
    </div>
    <div class="opts">
      <strong>Nouveau compte</strong>
      <label>Nom <input v-model="newName" :disabled="busy"></label>
      <label>Mot de passe <input type="password" v-model="newUserPw" autocomplete="new-password" :disabled="busy"></label>
      <label><input type="checkbox" v-model="newAdmin" :disabled="busy"> Administrateur</label>
      <NButton variant="primary" size="sm" :disabled="busy || !newName" @click="create"><UserPlus :size="13" /> Créer</NButton>
    </div>
  </div>
</template>

<style scoped>
.opts { display: flex; flex-direction: column; gap: 8px; margin: 12px 0; max-width: 520px; }
.opts label { display: flex; gap: 8px; align-items: center; font-size: 13px; }
</style>
