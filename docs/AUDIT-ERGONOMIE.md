# Audit ergonomique — NiTriTe (PR #117)

> Objectif fixé par Momo : **on doit capter direct où sont les choses**. Rangement
> par tâche (« ce que je viens faire »), libellés nets, accents corrects.
> Ce document liste ce qui a été corrigé dans cette PR et ce qui reste, avec les
> emplacements précis, pour la session qui build/teste.

## Méthode
Capture des 50 pages (thème sombre, modèle Forge, 1440×900) via une spec Playwright
jetable + revue visuelle. Aucun **débordement horizontal** détecté sur aucune page.
Les erreurs « tauri mock » à l'écran sont normales (pas de backend dans le navigateur).

---

## 1. Corrigé dans cette PR (vérifié : vue-tsc + vitest + Playwright verts)

### Diagnostic — rangement des onglets (`src/data/diagnosticTabs.ts`)
- **WSL / Linux** déplacé de *Réseau* → *Système* (ce n'est pas du réseau).
- **Tests matériel** déplacé de *Outils* → *Périphériques* (il teste écran, clavier,
  souris, HP, micro, webcam — des périphériques).
- Icônes différenciées là où deux onglets du **même groupe** avaient la même icône
  (nuisait à la reconnaissance) :
  - *BIOS/UEFI* `CircuitBoard` → `Cog` (Carte Mère garde `CircuitBoard`) ;
  - *GPU* `Monitor` → `Tv` (Système OS garde `Monitor`) ;
  - *Historique Perf* `Activity` → `History` (Performances garde `Activity`).
- Libellé *« Historique Perf »* → *« Historique Perf. »* (cohérent avec la sidebar).

### Page Outils (`src/pages/ToolsPage.vue`)
- **Double en-tête supprimé** : la page avait à la fois une bannière héro
  (« Boîte à Outils ») **et** un titre `<h1>Outils Systeme</h1>` avec un sous-titre
  quasi identique. On garde la bannière héro (motif cohérent avec les autres pages).
- Accents : « Aucun outil trouve » → « trouvé ».

### Accents des sous-titres/héros vus à l'écran (display, sans risque)
- `StatsReportsPage` : « generation de rapports systeme » → « génération … système » ; « Uptime systeme » → « système ».
- `TerminalPage` : « Executeur de commandes systeme » → « Exécuteur … système ».
- `ScanVirusPage` : « analyse de securite » → « sécurité ».
- `DriversPage` : « pilotes systeme installes » → « système installés ».
- `OptimizationsPage` : « fichiers temporaires du systeme » → « système ».
- `BackupPage` : « votre systeme » → « système » ; « Elements a sauvegarder » →
  « Éléments à sauvegarder » ; « Sauvegardes precedentes » → « précédentes » ;
  « Aucune sauvegarde trouvee » → « trouvée ».

---

## 2. Reste à faire (chantier pour la session build/test)

### 2.1 Accents manquants — répandu (~30 fichiers, ~150+ chaînes)
C'est le point le plus visible. **Attention : à faire avec le compilateur**, car
les mots non accentués sont mêlés à du **code** à ne pas toucher (`id: "systeme"`,
`command:`, `category:`, chemins, comparaisons). **Ne pas faire de `sed` aveugle.**

Règle sûre : ne corriger que le **texte d'affichage** (contenu de balises, props
`title`/`desc`/`subtitle`/`placeholder`/`label` destinées à l'écran). Vérifier
après coup que `id`/`command`/clés d'objet et comparaisons `===` sont inchangés,
puis `npx vue-tsc --noEmit` + `npx vitest run` + la spec visuelle.

Pages les plus touchées (ordre décroissant, approximatif) :
`DocumentationPage`, `LogsPage`, `MissionsPage`, `BootLabPage`, `ToolsPage`
(catalogue d'outils : beaucoup de `description:` à accentuer — ce sont des libellés
affichés, pas des commandes), `SettingsPage`, `ScanVirusPage`, `PortablesPage`,
`DataRecoveryPage`, `OptimizationsPage`, `NetworkPage`, `KnowledgeBasePage`,
`HostsEditorPage`, `BackupPage`, puis une longue traîne à 2–4 chaînes chacune.

Repérage : `grep -nP '\b(systeme|reseau|securite|parametres|donnees|operation|necessaire|completee?|generation|recuperation|materiel|integre|verifie\w*|supprimee?|installee?s?|activee?s?|precedente?s?|trouvee?|memoire|peripherique|frequence)\b' src/pages/XxxPage.vue`
puis trier à la main code vs affichage.

### 2.2 En-têtes de page incohérents
Trois motifs coexistent :
- **bannière héro** `DiagBanner` (icône + titre + desc) — ex. Outils, Nettoyeur, Désinstallateur, Sauvegarde ;
- **titre simple** `<h1>` + `.page-subtitle` — ex. Diagnostic, Drivers, Terminal ;
- **titre inline avec onglets** — ex. Réseau.

→ Choisir **un** motif par type de page et l'appliquer partout (proposition :
bannière héro `DiagBanner` pour toutes les pages « outil », titre simple pour les
pages « inventaire/lecture »). Le double en-tête d'Outils est déjà corrigé ; vérifier
qu'aucune autre page ne cumule héro + titre simple.

### 2.3 Doublons sidebar ↔ onglets Diagnostic
Même fonction atteignable sous deux noms, parfois différents. À arbitrer (un seul
point d'entrée, ou doublon assumé avec le **même** libellé) :

| Fonction | Sidebar | Diagnostic |
|---|---|---|
| Boot Manager | Maintenance → « Boot Manager » | Windows → « Boot Manager » |
| Nettoyeur | Maintenance → « Nettoyeur Avancé » | Windows → « Nettoyeur » |
| Benchmark | Performance → « Benchmark » | Outils → « Benchmark » |
| Historique Perf. | Performance → « Historique Perf. » | Outils → « Historique Perf. » |
| Activation | Maintenance → « Activation Windows » | Windows → « Activation » |
| Bluetooth | Réseau → « Bluetooth » | Périphériques → « Bluetooth » |
| Hosts | Réseau → « Éditeur Hosts » | Réseau → « Fichier Hosts » |
| Boîte à outils | Maintenance → « Outils Système » (/tools) | Outils → « Boîte à Outils » |

Remarque : *Nettoyeur* et *Boot Manager* sont des **actions**, alors que le reste de
Diagnostic est de la **lecture/inventaire**. Envisager de les retirer du groupe
*Windows* de Diagnostic (ou de les marquer clairement comme actions).

### 2.4 Libellés FR/EN à harmoniser
Choisir une règle (tout FR, ou noms propres EN assumés) : Benchmark, Boot Manager,
Hash Checker, WiFi Analyzer, DNS Switcher, Master Install, Turbo Mode, Docker
Manager, « Scanner de Ports » (sidebar) vs « Port Scanner ».

### 2.5 Pistes transverses
- Uniformiser les bannières d'avertissement sur la convention des nouveaux panneaux
  (`DiskClonePanel`, `UndeletePanel`, `HardwareTestsPanel` : `--info/--warning/--danger-muted`).
- Généraliser les **liens directs `?tab=`** (déjà faits pour Récupération et Clonage)
  aux autres pages à onglets, et enrichir `src/data/searchIndex.ts` pour que chaque
  fonction se trouve au Ctrl+K par le mot d'un technicien.
