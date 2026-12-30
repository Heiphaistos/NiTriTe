<script setup lang="ts">
import PageHeader from "@/components/ui/PageHeader.vue";
import { ref, computed, type Component } from "vue";
import NCard from "@/components/ui/NCard.vue";
import NSearchBar from "@/components/ui/NSearchBar.vue";
import {
  BookOpen, ChevronDown, ChevronRight,
  Rocket, Stethoscope, Download, Wrench,
  Save, Bot, Keyboard, Info,
  Monitor, Globe, Shield, HardDrive, Terminal,
  BarChart3, Lightbulb, AlertTriangle, Zap,
} from "lucide-vue-next";

interface DocSection {
  id: string;
  title: string;
  icon: Component;
  content: { type: "text" | "list" | "kbd" | "warning" | "tip"; value: string | string[] }[];
}

const search = ref("");
const appVersion = __APP_VERSION__;

const sections: DocSection[] = [
  {
    id: "premiers-pas",
    title: "Premiers pas",
    icon: Rocket,
    content: [
      { type: "text", value: "Bienvenue dans NiTriTe, votre outil de maintenance système tout-en-un." },
      { type: "text", value: "Au lancement, le Tableau de bord affiche un aperçu de l'état de votre système : CPU, RAM, disque et réseau." },
      { type: "list", value: [
        "Utilisez le menu latéral pour naviguer entre les différentes sections",
        "Cliquez sur le nom d'une catégorie pour replier/déplier le groupe",
        "Le bouton en haut de la sidebar permet de la replier complètement",
        "Utilisez Ctrl+K pour ouvrir la recherche rapide de pages",
      ] },
      { type: "tip", value: "Commencez par un Diagnostic complet pour obtenir un état des lieux détaillé de votre matériel." },
    ],
  },
  {
    id: "dashboard",
    title: "Tableau de bord",
    icon: BarChart3,
    content: [
      { type: "text", value: "Le Tableau de bord est le point d'entrée de l'application. Il affiche les métriques système essentielles en temps réel." },
      { type: "list", value: [
        "Score de santé global (0-100) calculé à partir du CPU, RAM et disque",
        "Graphiques en temps réel de l'utilisation des ressources",
        "Alertes automatiques si un seuil critique est dépassé",
        "Accès rapide aux actions les plus courantes (diagnostic, nettoyage, terminal)",
      ] },
      { type: "text", value: "Un score supérieur à 80 indique un système en bonne santé. En dessous de 50, des actions correctives sont recommandées." },
    ],
  },
  {
    id: "diagnostic",
    title: "Diagnostic système",
    icon: Stethoscope,
    content: [
      { type: "text", value: "La page Diagnostic analyse en profondeur votre matériel via WMI (Windows Management Instrumentation)." },
      { type: "list", value: [
        "Processeur : modèle, fréquence, nombre de cœurs/threads, architecture",
        "Mémoire RAM : capacité totale, type (DDR4/DDR5), fréquence, slots",
        "Stockage : disques, partitions, espace libre, type (SSD/HDD)",
        "GPU : carte graphique, VRAM, pilote installé",
        "Carte mère : fabricant, modèle, version BIOS",
        "Réseau : adaptateurs, IP, MAC, débit",
      ] },
      { type: "tip", value: "Exportez les résultats au format JSON pour archivage ou partage avec un technicien." },
    ],
  },
  {
    id: "monitoring",
    title: "Monitoring temps réel",
    icon: Monitor,
    content: [
      { type: "text", value: "Le Monitoring affiche les métriques système en temps réel avec un rafraîchissement configurable." },
      { type: "list", value: [
        "Utilisation CPU et RAM en pourcentage avec graphique",
        "Top processus consommateurs triés par usage CPU/RAM",
        "Débit réseau entrant/sortant en temps réel",
        "Espace disque utilisé sur chaque partition",
      ] },
      { type: "text", value: "L'intervalle de rafraîchissement peut être ajusté dans les Paramètres (500 ms à 5000 ms)." },
      { type: "warning", value: "Un intervalle trop court (< 500ms) peut impacter les performances sur les machines anciennes." },
    ],
  },
  {
    id: "reseau",
    title: "Réseau",
    icon: Globe,
    content: [
      { type: "text", value: "La page Réseau fournit une vue complète de votre configuration réseau." },
      { type: "list", value: [
        "Vue d'ensemble : nom d'hôte, domaine, adaptateurs actifs",
        "Adresses IP (IPv4/IPv6), masque, passerelle",
        "Connexions actives : protocole, port local/distant, état",
        "Test de ping vers un hôte avec mesure de latence",
      ] },
    ],
  },
  {
    id: "installation",
    title: "Installation d'applications",
    icon: Download,
    content: [
      { type: "text", value: "NiTriTe propose plus de 700 applications organisées en 29 catégories, installables via WinGet." },
      { type: "list", value: [
        "Recherchez par nom ou filtrez par catégorie (Navigateurs, Bureautique, Dev...)",
        "Cliquez sur 'Installer' pour lancer l'installation silencieuse",
        "La progression est affichée en temps réel dans les logs",
        "Master Install : sélectionnez plusieurs apps et installez-les en un clic",
      ] },
      { type: "warning", value: "WinGet doit être installé sur le système. NiTriTe vérifie automatiquement sa présence." },
      { type: "tip", value: "Utilisez Master Install pour configurer rapidement un nouveau PC de travail." },
    ],
  },
  {
    id: "portables",
    title: "Applications portables",
    icon: HardDrive,
    content: [
      { type: "text", value: "Les applications portables fonctionnent sans installation Windows." },
      { type: "list", value: [
        "Téléchargez l'application depuis le lien fourni",
        "Extrayez les fichiers dans le dossier logiciel/<nom_app>/ à côté de NiTriTe",
        "Lancez l'application directement depuis la page Portables",
        "Idéal pour les clés USB de dépannage",
      ] },
      { type: "text", value: "18 applications portables sont référencées : outils système (Sysinternals, CPU-Z, GPU-Z...), réseau (PuTTY, WinSCP...), multimedia (VLC) et utilitaires." },
    ],
  },
  {
    id: "maintenance",
    title: "Maintenance & Optimisation",
    icon: Wrench,
    content: [
      { type: "text", value: "Les outils de maintenance permettent de garder votre système propre et performant." },
      { type: "list", value: [
        "Nettoyage : fichiers temporaires, corbeille, cache navigateur",
        "Drivers : liste complète avec export CSV, détection des pilotes obsolètes",
        "Mises à jour : vérification via WinGet des applications à mettre à jour",
        "Antivirus : lancement de scans Windows Defender (rapide ou complet)",
        "Outils Windows : plus de 500 outils système accessibles en un clic",
      ] },
    ],
  },
  {
    id: "sauvegarde",
    title: "Sauvegarde système",
    icon: Save,
    content: [
      { type: "text", value: "La page Sauvegarde permet de créer des copies de sécurité de la configuration système." },
      { type: "list", value: [
        "Applications installées (liste complète)",
        "Configuration des pilotes",
        "Paramètres réseau (IP, DNS, passerelle)",
        "Programmes au démarrage",
        "Variables d'environnement",
        "Règles de pare-feu",
        "Favoris navigateur (Chrome, Edge, Brave)",
        "Clé de licence Windows",
      ] },
      { type: "text", value: "Les sauvegardes sont stockées dans le dossier backups/ au format JSON avec horodatage." },
    ],
  },
  {
    id: "terminal",
    title: "Terminal & Scripts",
    icon: Terminal,
    content: [
      { type: "text", value: "Le Terminal intégré permet d'exécuter des commandes système sans ouvrir cmd.exe." },
      { type: "list", value: [
        "Historique de commandes navigable avec les flèches haut/bas",
        "Affichage stdout et stderr avec coloration",
        "133 scripts pré-intégres organisés en 11 catégories",
      ] },
      { type: "text", value: "Catégories de scripts : Diagnostic, Drivers, Nettoyage, Performance, Registre, Réparation, Réseau, Sauvegardes, Sécurité, Tweaks, Utilisateurs." },
      { type: "warning", value: "Certains scripts nécessitent des droits administrateur pour fonctionner correctement." },
    ],
  },
  {
    id: "ia",
    title: "Assistant IA (Ollama)",
    icon: Bot,
    content: [
      { type: "text", value: "L'Assistant IA est un assistant conversationnel basé sur Ollama qui diagnostique et résout les problèmes." },
      { type: "list", value: [
        "Décrivez votre problème en langage naturel",
        "L'IA propose des solutions adaptées à votre contexte système",
        "Exécution de commandes système sécurisées avec confirmation",
        "Deux moteurs au choix, 100 % locaux et gratuits : llama.cpp portable (par défaut, rien à installer) ou Ollama (http://localhost:11434)",
      ] },
      { type: "tip", value: "Pour Ollama : configurez l'URL et le modèle dans les Paramètres, puis choisissez « Ollama » en haut de la page Assistant IA." },
    ],
  },
  {
    id: "securite",
    title: "Sécurité",
    icon: Shield,
    content: [
      { type: "text", value: "NiTriTe intègre des outils de sécurité pour protéger votre système." },
      { type: "list", value: [
        "Scan antivirus via Windows Defender (rapide ou complet)",
        "Vérification du statut de la protection en temps réel",
        "Base de connaissances avec guides de sécurité",
        "Scripts de diagnostic sécurité (audit pare-feu, ports ouverts...)",
      ] },
    ],
  },
  {
    id: "ia-portable",
    title: "IA locale portable (llama.cpp)",
    icon: Bot,
    content: [
      { type: "text", value: "L'assistant IA de NiTriTe fonctionne en mode 100% portable : aucune installation sur le PC cible. Tout tourne depuis le dossier de l'application." },
      { type: "list", value: [
        "Étape 1 — Téléchargez le moteur IA (llama-server.exe) depuis l'onglet Assistant IA",
        "Étape 2 — Téléchargez un modèle GGUF depuis le catalogue (24 modèles, de 0,7 à 20 Go)",
        "Étape 3 — Démarrez le serveur et posez vos questions",
        "Le moteur et les modèles sont stockés dans logiciel/AI/ et models/",
        "Aucune trace laissée sur le système cible",
      ] },
      { type: "tip", value: "Modèle recommandé : Qwen 3 4B (2,5 Go, très bon en français). Sur un PC modeste : Llama 3.2 3B." },
      { type: "warning", value: "Le chargement du modèle peut prendre 30-60 secondes selon votre disque et la taille du modèle." },
    ],
  },
  {
    id: "raccourcis",
    title: "Raccourcis clavier",
    icon: Keyboard,
    content: [
      { type: "kbd", value: [
        "Ctrl+K|Recherche rapide de pages",
        "Ctrl+B|Replier/déployer la sidebar",
        "Ctrl+1 … Ctrl+0|Premier outil de la section 1 à 10 du menu",
        "Alt+← / Alt+→|Page précédente / suivante",
        "Ctrl+Maj+M|Modèle d'interface suivant",
        "?|Afficher tous les raccourcis",
        "Échap|Fermer la fenêtre modale active",
        "↑ ↓|Naviguer dans la recherche/historique terminal",
        "Entrée|Valider la sélection/commande",
      ] },
    ],
  },
];

const expanded = ref<Set<string>>(new Set(["premiers-pas"]));

function toggle(id: string) {
  if (expanded.value.has(id)) {
    expanded.value.delete(id);
  } else {
    expanded.value.add(id);
  }
}

function expandAll() {
  sections.forEach((s) => expanded.value.add(s.id));
}

function collapseAll() {
  expanded.value.clear();
}

const filteredSections = computed(() => {
  if (!search.value) return sections;
  const q = search.value.toLowerCase();
  return sections.filter((s) => {
    if (s.title.toLowerCase().includes(q)) return true;
    return s.content.some((c) => {
      if (typeof c.value === "string") return c.value.toLowerCase().includes(q);
      return c.value.some((v) => v.toLowerCase().includes(q));
    });
  });
});
</script>

<template>
  <div class="docs-page">
    <PageHeader>
      <template #subtitle>Guide complet d'utilisation de NiTriTe — {{ sections.length }} sections</template>
      <div class="header-actions">
        <button class="action-btn" @click="expandAll">Tout déployer</button>
        <button class="action-btn" @click="collapseAll">Tout replier</button>
      </div>
    </PageHeader>

    <NSearchBar v-model="search" placeholder="Rechercher dans la documentation..." />

    <div class="accordion-list">
      <NCard v-for="section in filteredSections" :key="section.id" padding="none">
        <button class="accordion-header" @click="toggle(section.id)">
          <div class="accordion-left">
            <component :is="section.icon" :size="16" style="color: var(--accent-primary)" />
            <span>{{ section.title }}</span>
          </div>
          <ChevronDown v-if="expanded.has(section.id)" :size="16" />
          <ChevronRight v-else :size="16" />
        </button>
        <div v-if="expanded.has(section.id)" class="accordion-body">
          <template v-for="(block, i) in section.content" :key="i">
            <p v-if="block.type === 'text'" class="doc-text">{{ block.value }}</p>

            <ul v-else-if="block.type === 'list'" class="doc-list">
              <li v-for="(item, j) in (block.value as string[])" :key="j">{{ item }}</li>
            </ul>

            <div v-else-if="block.type === 'kbd'" class="kbd-grid">
              <div v-for="(item, j) in (block.value as string[])" :key="j" class="kbd-row">
                <kbd>{{ item.split('|')[0] }}</kbd>
                <span>{{ item.split('|')[1] }}</span>
              </div>
            </div>

            <div v-else-if="block.type === 'warning'" class="doc-warning">
              <AlertTriangle :size="14" />
              <span>{{ block.value }}</span>
            </div>

            <div v-else-if="block.type === 'tip'" class="doc-tip">
              <Lightbulb :size="14" />
              <span>{{ block.value }}</span>
            </div>
          </template>
        </div>
      </NCard>
    </div>

    <div v-if="filteredSections.length === 0" class="empty-state">
      Aucune section ne correspond à "{{ search }}"
    </div>

    <!-- Quick tips -->
    <NCard>
      <template #header>
        <div class="section-header"><Zap :size="16" /><span>Astuces rapides</span></div>
      </template>
      <div class="tips-list">
        <div class="tip-item">Lancez un diagnostic complet après chaque mise à jour majeure de Windows.</div>
        <div class="tip-item">Utilisez Master Install pour configurer rapidement un nouveau PC.</div>
        <div class="tip-item">Exportez régulièrement un rapport système pour suivre l'évolution de votre matériel.</div>
        <div class="tip-item">Le Terminal intégré évite de basculer vers cmd.exe ou PowerShell.</div>
        <div class="tip-item">Programmez vos sauvegardes config avant toute intervention lourde (réinstallation, changement matériel).</div>
        <div class="tip-item">Utilisez les applications portables sur une clé USB pour dépanner des PC sans internet.</div>
      </div>
    </NCard>

    <!-- About -->
    <NCard>
      <template #header>
        <div class="section-header"><Info :size="16" /><span>A propos de NiTriTe</span></div>
      </template>
      <div class="about-info">
        <div class="about-row"><span>Application</span><span>NiTriTe</span></div>
        <div class="about-row"><span>Version</span><span>{{ appVersion }}</span></div>
        <div class="about-row"><span>Stack</span><span>Tauri v2 + Rust + Vue 3 + TypeScript</span></div>
        <div class="about-row"><span>IA</span><span>llama.cpp portable + Ollama</span></div>
        <div class="about-row"><span>Onglets diagnostic</span><span>33 onglets, 7 catégories</span></div>
        <div class="about-row"><span>Auteur</span><span>Momo</span></div>
        <div class="about-row"><span>Licence</span><span>Usage interne</span></div>
      </div>
    </NCard>
  </div>
</template>

<style scoped>
.docs-page {
  display: flex;
  flex-direction: column;
  gap: 16px;
}
.page-subtitle { color: var(--text-muted); font-size: 13px; margin-top: 2px; }
.header-actions { display: flex; gap: 8px; }
.action-btn {
  padding: 6px 12px;
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  background: var(--bg-secondary);
  color: var(--text-muted);
  font-family: inherit;
  font-size: 12px;
  cursor: pointer;
  transition: all var(--transition-fast);
}
.action-btn:hover { background: var(--bg-tertiary); color: var(--text-primary); }

.section-header { display: flex; align-items: center; gap: 8px; }

.accordion-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.accordion-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  width: 100%;
  padding: 14px 16px;
  border: none;
  background: none;
  cursor: pointer;
  font-family: inherit;
  font-size: 14px;
  font-weight: 500;
  color: var(--text-primary);
  transition: background var(--transition-fast);
}
.accordion-header:hover { background: var(--bg-tertiary); }
.accordion-left { display: flex; align-items: center; gap: 10px; }

.accordion-body {
  padding: 0 16px 16px;
  display: flex;
  flex-direction: column;
  gap: 10px;
  border-top: 1px solid var(--border);
  padding-top: 12px;
  margin: 0 16px 16px;
}

.doc-text {
  font-size: 13px;
  color: var(--text-secondary);
  line-height: 1.7;
}

.doc-list {
  margin: 0 0 0 20px;
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.doc-list li {
  font-size: 13px;
  color: var(--text-secondary);
  line-height: 1.6;
}

.kbd-grid {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.kbd-row {
  display: flex;
  align-items: center;
  gap: 12px;
  font-size: 13px;
  color: var(--text-secondary);
}
.kbd-row kbd {
  padding: 3px 8px;
  border: 1px solid var(--border);
  border-radius: 4px;
  background: var(--bg-tertiary);
  font-family: "JetBrains Mono", monospace;
  font-size: 12px;
  color: var(--accent-primary);
  min-width: 80px;
  text-align: center;
}

.doc-warning {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 10px 14px;
  background: rgba(234, 179, 8, 0.08);
  border: 1px solid rgba(234, 179, 8, 0.2);
  border-radius: var(--radius-md);
  font-size: 13px;
  color: var(--warning);
}
.doc-tip {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 10px 14px;
  background: var(--accent-muted);
  border: 1px solid rgba(var(--accent-primary-rgb, 249, 115, 22), 0.2);
  border-radius: var(--radius-md);
  font-size: 13px;
  color: var(--accent-primary);
}

.tips-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.tip-item {
  padding: 8px 12px;
  background: var(--bg-tertiary);
  border-radius: var(--radius-md);
  font-size: 13px;
  color: var(--text-secondary);
  border-left: 3px solid var(--accent-primary);
}

.about-info {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.about-row {
  display: flex;
  justify-content: space-between;
  font-size: 13px;
  padding: 6px 0;
  border-bottom: 1px solid var(--border);
}
.about-row span:first-child { color: var(--text-muted); }
.about-row span:last-child { color: var(--text-primary); font-weight: 500; }

.empty-state {
  text-align: center;
  padding: 40px;
  color: var(--text-muted);
  font-size: 14px;
}
</style>
