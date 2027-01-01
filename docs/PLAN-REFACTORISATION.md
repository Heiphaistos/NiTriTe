# Plan de restructuration / refactorisation de Nitrite (Rust + Vue)

Objectif (Momo, 2026-12-12) : **aucun fichier au-dessus de 500 lignes**, plus de maintenabilité, **zéro régression**, tout testé. Même méthode que ForgeChat (phases courtes, une branche par phase, preuves avant fusion).

## 1. État mesuré (2026-12-12, branche `profile-fix-apf`)

| | Fichiers > 500 lignes | Total |
|---|---|---|
| Rust (`src-tauri/src`) | **37** (plus gros : `winpe.rs` 993, `llamacpp.rs` 987, `scripts/executor.rs` 947, `system_detailed.rs` 878, `uninstaller.rs` 877, `iso_catalog/transfers.rs` 849) | 51 020 lignes |
| Front (`src`) | **38** (plus gros : `BackupPage.vue` 905, `StatsReportsPage.vue` 844, `data/searchIndex.ts` 841, `ScanVirusPage.vue` 833, `UpdatesPage.vue` 818) | 72 330 lignes |

Points structurels :
- `lib.rs` (664 l.) + `lib_core_cmds.rs`, `lib_recovery_cmds.rs`, `lib_extended_cmds.rs`, `lib_diagnostic_extra_a/b.rs`, `lib_ai_scripts_cmds.rs` : des commandes Tauri vivent à la racine de la crate au lieu d'être dans leur domaine. Une liste `generate_handler!` unique et longue.
- Pages Vue de 700-900 lignes qui mélangent état, appels `invoke`, logique et gabarit (ex. `BackupPage`, `DataRecoveryPage`, `ClonePage`).
- Données statiques en `.ts` (`searchIndex.ts`, `kb/*`) : candidates à un découpage par section.
- Les modules neufs (`system/profile_fix`, `system/toolbox`) respectent déjà la règle (≤ 330 lignes/fichier) : ils servent de gabarit.

## 2. Règles de la refactorisation

1. **Comportement identique** : on déplace et on découpe, on ne change pas la logique dans la même phase. Les corrections vont dans des commits séparés.
2. **Un domaine = un dossier** : `mod.rs` mince (déclarations + ré-exports), un fichier par responsabilité, types dans `types.rs`, commandes Tauri dans `commands.rs`, logique pure dans des fichiers testables sans Tauri.
3. **Commandes Tauri** : chaque domaine expose ses commandes ; `lib.rs` n'aggrège que des listes par domaine (macro de regroupement) ; noms de commandes **inchangés** (le front les appelle par chaîne).
4. **Front** : une page = composition de composants (`components/<domaine>/`), état et appels dans un composable (`composables/use<Domaine>.ts`), styles dans des fichiers `.css` par domaine.
5. **Aucun fichier > 500 lignes** ; garde-fou CI : script `scripts/check-file-size.ps1` qui échoue au-delà (liste d'exceptions décroissante, vidée à la fin).
6. Jamais plusieurs gros builds en parallèle (PC partagé) ; `CARGO_INCREMENTAL=0`, `-j 2`.

## 3. Filet de sécurité AVANT de toucher au code (phase 0)

- **Inventaire des contrats** : extraire la liste des commandes Tauri (noms + signatures) et la liste des `invoke("...")` du front ; comparaison automatique avant/après chaque phase (rien ne disparaît, rien ne change de nom ni de forme).
- **Tests de caractérisation** : pour chaque module découpé, des tests qui figent le comportement actuel (entrées/sorties des fonctions pures, JSON renvoyés par les commandes lisibles sans effet de bord). Les commandes destructives sont testées dans **Windows Sandbox** (`scripts/sandbox/`, tests `#[ignore]` gardés par `sandbox_only()`).
- **Référence visuelle** : captures des pages principales (Playwright `e2e/` existant) avant/après, comparées à l'œil et par différence de pixels.
- **Build de référence** : `cargo check`, `cargo test --lib`, `vue-tsc --noEmit`, `vitest run`, build Tauri release, lancement de l'exe + fermeture propre (règle « fermeture propre »), tag Git avant chaque phase.
- Prérequis : `npm ci` (pas de `node_modules` aujourd'hui), vérifier que `vitest` et `playwright` tournent.

## 4. Phases (ordre par risque croissant, chacune sur sa branche `refacto/pN-*`)

| Phase | Contenu | Risque |
|---|---|---|
| P0 | Filet de sécurité ci-dessus + script de taille + inventaire des commandes/invoke | nul |
| P1 | **Données statiques** : `searchIndex.ts`, `kb/*`, `navDescriptions`, `portableApps` découpés par section ; zéro logique | très faible |
| P2 | **Rust, modules « feuilles »** sans état partagé : `winpe.rs`, `usb_workshop/*`, `iso_catalog/transfers.rs`, `system_detailed.rs`, `extra.rs`, `extras/*`, `net_tools.rs`, `sensors.rs`, `info.rs`, `monitor.rs` | faible |
| P3 | **Racine de la crate** : éclater `lib_*_cmds.rs` et `lib.rs` vers leurs domaines, regrouper `generate_handler!` par domaine | moyen (noms de commandes à préserver) |
| P4 | **Rust, modules à état / E-S sensibles** : `scripts/executor.rs`, `installer/uninstaller.rs`, `ai/llamacpp.rs`, `backup/collector/*`, `system/clone.rs`, `partition.rs`, `advanced_recovery.rs`, `data_recovery/*`, `driver_updater.rs`, `sam_editor.rs` (données utilisateur : tests Sandbox obligatoires) | moyen-élevé |
| P5 | **Front, composants et CSS** : `diagnostic.css`, `tab-styles.css`, `DiagTab*.vue`, `PartitionManagerTab.vue`, `WinPEToolsPanel.vue` | faible |
| P6 | **Front, pages** : extraire composables + sous-composants pour les ~25 pages > 500 lignes (ordre : `DataRecoveryPage`, `BackupPage`, `ClonePage`, `UpdatesPage`, `ScanVirusPage`, …) ; stores `themeEditor.ts`, `App.vue` | moyen |
| P7 | Nettoyage : code mort, doublons (`find_duplicates`…), règle de taille en CI sans exception, documentation d'architecture, mise à jour de `README.md` | faible |

Chaque phase : branche → découpage → `cargo check`/`test`, `vue-tsc`, `vitest` → comparaison des contrats (commandes/invoke) → captures avant/après → lancement réel de l'app → revue (`code-review`) → fusion seulement si tout est vert. Version incrémentée (mineur) à chaque fusion, CHANGELOG mis à jour.

## 5. Critères d'acceptation

- 0 fichier > 500 lignes (script CI vert, liste d'exceptions vide).
- Liste des commandes Tauri et des `invoke` **identique** avant/après (diff vide).
- Tous les tests existants + de caractérisation verts ; tests Sandbox verts.
- Captures des pages principales identiques (ou améliorations validées par Momo).
- L'exe se lance, se met à jour (chaîne d'auto-update testée N → N+1) et se ferme proprement sans processus résiduel.

## 6. Risques et parades

- **Renommage involontaire d'une commande** → diff automatique des contrats en phase 0, bloquant.
- **Effets de bord cachés dans de gros fichiers** → tests de caractérisation avant découpage ; déplacement par blocs entiers.
- **Régression visuelle** → captures Playwright avant/après, relues à l'œil.
- **Charge machine** → un seul build lourd à la fois, branches courtes, `target/` hors dépôt.
- **Perte de travail** → tag Git par phase, dépôt privé GitHub à jour (règle « copie de secours »).

## 7. Décisions à valider par Momo

1. Ordre des phases (proposition ci-dessus) et début après la fin de l'intégration des outils Carifred.
2. Autorisation de pousser les branches `refacto/*` sur le dépôt privé.
3. Tolérance visuelle : « identique au pixel » ou « identique à l'œil » pour les pages.
