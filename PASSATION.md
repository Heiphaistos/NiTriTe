# Passation — PR #117 (branche `audit-garde-fous-debloat`)

> Document pour la session qui reprend : elle teste, build, et poursuit (notamment l'ergonomie du reste).
> Tout le travail décrit est **poussé** sur la branche. PR #117 ouverte, non fusionnée.
> CI verte au dernier commit (`cbf38c1`) **sauf** « Build NiTriTe Agent (Windows) », déjà cassé sur `main` (non lié à cette PR).

## 1. Ce qui a été fait

Audit complet + garde-fous + nouvelles fonctions, toutes en lecture seule sur le disque source quand c'est de la récupération.

| Domaine | Où dans l'UI | État |
|---|---|---|
| Garde-fous généraux, suivi des opérations longues (%, temps, pause/reprise/arrêt) | partout (`system::jobs`, `JobsPanel`, `JobInline`) | fait |
| Debloat réversible inspiré de ForgeOpti (niveaux de risque, rollback, point de restauration) | Optimisations → `TweaksPanel` | fait |
| Aucune trace chez le client (données à côté de NiTriTe, processus tués à la sortie) | transversal (`utils/paths.rs`, `cleanup_on_exit`) | fait |
| SMART complet (SATA/NVMe/boîtiers USB), exports individuels + dans Scan PC | Diagnostic → Disques → `DiskHealthPanel` | fait |
| Test de capacité réelle / disque contrefait + indice de confiance | Diagnostic → Disques (modal) | fait |
| Batterie : test de décharge mesuré (autonomie et capacité réelles), courbe, export | Diagnostic → Batterie → `BatteryTestPanel` | fait |
| Perf : monitoring natif WMI (plus de PowerShell par tick), démarrage borné | `system::monitor`, `App.vue` | fait |
| **Clonage disque à disque** (EFI/MBR, FAT32/NTFS/exFAT, plus grand/plus petit, USB, démarrable) | Clonage Système → « Disque à disque » → `DiskClonePanel` | fait |
| **Fichiers supprimés** (lecture directe de la MFT, état honnête, copie gardée, vérif. signature) | Récupération → « Fichiers supprimés » → `UndeletePanel` | fait |
| **Image de disque abîmé** multi-passes (ddrescue-like), carte + reprise | Récupération → « Disque abîmé : image » → `DiskImagerTab` | fait |
| **Compte Microsoft hors ligne : dissocier** (retour en compte local sans mot de passe) | WinPE → Comptes → bouton « Dissocier » | fait |
| **Tests matériel manuels** (écran/pixels morts, clavier AZERTY, souris, HP G/D, micro, webcam) | Diagnostic → Tests matériel → `HardwareTestsPanel` | fait |
| Ergonomie : récupération rangée par besoin, liens directs `?tab=`, recherche des nouveautés, menu Stockage réordonné | — | fait (partiel, voir §4) |

### Modules Rust clés créés
- `src-tauri/src/system/disk_clone/` : `plan.rs` (plan de partitions), `layout.rs` (inventaire + garde-fous cible), `ntfs.rs` (lecture directe boot/MFT/$Bitmap), `raw.rs` (copie par blocs + vérif.), `files.rs` (copie fidèle BackupRead/Write : droits, flux ADS, liens, jonctions), `exec.rs` (exécution gardée, instantané VSS **uniquement si source = disque Windows en marche**), `e2e_tests.rs` (essais sur disques virtuels).
- `src-tauri/src/system/rescue.rs` : moteur d'image de disque mourant (passe rapide → retour → grattage secteur → nouvelles tentatives ; carte format ddrescue ; reprise).
- `src-tauri/src/system/undelete.rs` : scan MFT, évaluation honnête (intact / récupérable / écrasé / perdu), récupération gardée, verdict après copie (vide TRIM / signature KO → jamais « récupéré »).
- `src-tauri/src/system/sam_editor.rs` : ajout `dissocier_compte_microsoft` (retire seulement les valeurs de rattachement MS connues + blanchit).

## 2. Ce qui est vérifié (CI Windows réelle, disques virtuels)

Tests `e2e_` lancés sur `windows-latest` (`cargo test --lib e2e_ -- --ignored`) — **verts** :
- clonage vers disque plus grand (copie des blocs occupés + extension) et plus petit (fichier par fichier) ; contenu comparé octet par octet ; source inchangée ;
- refus d'un disque trop petit, refus d'une cible dont l'identité a changé (rien n'est effacé) ;
- lecture bloc par bloc d'un instantané du Windows en marche ;
- récupération d'un **vrai** fichier supprimé (TRIM coupé), identique à l'original, liens/jonctions/ADS préservés.

Unitaires : 732 tests Rust + 304 vitest + 56 Playwright, verts.

## 3. ⚠️ Limites — PAS testé sur vrai matériel (à faire avant un client)

- **Démarrage d'un Windows cloné** : les disques d'essai n'ont pas de vrai Windows, donc `bcdboot` n'est pas vérifié de bout en bout. → cloner un vrai PC, vérifier qu'il boote avant d'effacer la source.
- **Clonage depuis le disque système en marche** (chemin instantané VSS en conditions réelles).
- **Vrais boîtiers USB externes** (ponts ASMedia/Realtek/JMicron pour SMART et clonage).
- **Image d'un disque réellement mourant** (secteurs défectueux, lenteurs, reprise après coupure).
- **Dissociation compte Microsoft** : aucun essai sur une vraie base SAM liée MS. Vérifier connexion locale + PIN Hello résiduel.
- **Micro / webcam** dans la fenêtre de l'app (permissions getUserMedia selon la webview Tauri).
- Partition réduite → fichiers **EFS non copiés** (listés), MBR >4 partitions logiques **refusé**, supprimés compressés/chiffrés NTFS **non récupérés**, pas de **récupération par signatures** (si la MFT elle-même est perdue).

## 4. Reste à faire

- **Intégration Odoo** (demandé, pas commencé) : il faut de Momo → URL de l'instance, accès API (user + clé), et à quoi rattacher (fiche client / ticket / intervention).
- **Pose d'un mot de passe local hors ligne** (actuellement : blanchiment + dissociation seulement ; le MDP se remet ensuite depuis Windows).
- **Audit ergonomique du reste de l'app** → voir §5, chantier principal pour cette session.
- Parcours agent web (`Build NiTriTe Agent`) : cassé sur `main` (agent 8.235.0 vs app 8.242.0), chantier séparé.

## 5. Audit ergonomique du reste → **voir `docs/AUDIT-ERGONOMIE.md`**

Audit complet (50 pages capturées, aucun débordement horizontal). **Déjà corrigé dans cette PR** (vérifié vue-tsc + vitest + Playwright) :
- Diagnostic : WSL déplacé en *Système*, Tests matériel en *Périphériques* ; icônes différenciées (BIOS/GPU/Historique Perf) ; libellé « Historique Perf. » harmonisé.
- Page Outils : double en-tête supprimé (héro conservé) + accents.
- Accents des sous-titres/héros visibles corrigés (Stats, Terminal, ScanVirus, Drivers, Optimisations, Sauvegarde).

**Reste** (détaillé dans le doc, avec emplacements et méthode sûre) : sweep des accents manquants (~30 fichiers, à faire **avec le compilateur**, pas de `sed` aveugle), harmonisation des en-têtes de page, arbitrage des doublons sidebar↔Diagnostic, cohérence FR/EN, généralisation des liens `?tab=`.

### (Référence) Principe : organisation par tâche (« ce que je viens faire »), pas par technique.

### 5.1 Doublons sidebar ↔ onglets Diagnostic (même fonction à deux endroits)
Une même chose est atteignable sous deux noms, parfois différents. À arbitrer (garder un seul point d'entrée, ou assumer le doublon avec le **même** libellé) :

| Fonction | Sidebar | Diagnostic (onglet / groupe) |
|---|---|---|
| Boot Manager | Maintenance → « Boot Manager » | Windows → « Boot Manager » |
| Nettoyeur | Maintenance → « Nettoyeur Avancé » (/cleaner) | Windows → « Nettoyeur » |
| Benchmark | Performance → « Benchmark » | Outils → « Benchmark » |
| Historique Perf | Performance → « Historique Perf. » | Outils → « Historique Perf » |
| Activation | Maintenance → « Activation Windows » | Windows → « Activation » |
| Bluetooth | Réseau → « Bluetooth » | Périphériques → « Bluetooth » |
| Hosts | Réseau → « Éditeur Hosts » | Réseau → « Fichier Hosts » |
| WSL | Terminal → « WSL Linux » | Réseau → « WSL / Linux » |
| Boîte à outils | Maintenance → « Outils Système » (/tools) | Outils → « Boîte à Outils » |

### 5.2 Rangements douteux
- Diagnostic → groupe **Réseau** contient « WSL / Linux » (ce n'est pas du réseau → groupe Système/Terminal).
- Diagnostic → groupe **Windows** contient « Nettoyeur » et « Boot Manager » (ce sont des **actions**, pas de l'inventaire ; le reste de Diagnostic est de la lecture).
- « Tests matériel » est dans **Outils** ; discutable, il teste des **périphériques** (écran, clavier, micro, webcam) → envisager groupe Périphériques.

### 5.3 Libellés
- **Faute** : « Scan Avancée » → « Scan avancé » (scan = masculin). Fichier `src/data/diagnosticTabs.ts`.
- Incohérence FR/EN à harmoniser : Benchmark, Boot Manager, Hash Checker, WiFi Analyzer, DNS Switcher, Master Install, Turbo Mode, Docker Manager, Scanner de Ports/Port Scanner. Choisir une règle (tout FR, ou noms propres en EN assumés).
- « Historique Perf. » (sidebar) vs « Historique Perf » (diagnostic) : ponctuation incohérente.

### 5.4 Icônes
- Icône `Monitor` réutilisée pour OS, GPU et Écrans ; `CircuitBoard` pour BIOS **et** Carte Mère ; `Activity` pour Performances, Historique Perf, Processus, Connexions TCP. → différencier pour la reconnaissance visuelle.

### 5.5 Pistes transverses (non commencées)
- Harmoniser les en-têtes de page (hero + sous-titre + badge) : certains pages en ont, d'autres non.
- Uniformiser les bannières d'avertissement (couleurs `--info/--warning/--danger-muted`) : les nouveaux panneaux (`DiskClonePanel`, `UndeletePanel`, `HardwareTestsPanel`) posent une convention réutilisable.
- Généraliser les **liens directs `?tab=`** (déjà faits pour Récupération et Clonage) aux autres pages à onglets, et enrichir l'index de recherche (`src/data/searchIndex.ts`) pour que chaque fonction se trouve au Ctrl+K par le mot d'un technicien.

## 6. Repères techniques pour reprendre

- Environnement de vérif. Linux : `cargo check/test --target x86_64-pc-windows-gnu` ; harnais `/home/claude/rs-tests` (inclut les modules purs via `#[path]`). PowerShell 7 pour parser les scripts embarqués.
- CI Rust Windows : job « Rust Tests (Windows) » dans `.github/workflows/build.yml` (`cargo test --lib`, puis l'étape `e2e_ -- --ignored`).
- `gh` : REST uniquement (`gh api repos/Heiphaistos/nitrite/...`), GraphQL bloqué.
- Convention : réponses, commentaires de code et UI **en français** ; commit/push seulement quand demandé.
