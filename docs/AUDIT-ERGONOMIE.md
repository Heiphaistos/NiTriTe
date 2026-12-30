# Ergonomie de l'interface : règles et reste à faire

Remplace le premier audit. Deux points y étaient faux : la bannière `DiagBanner`
n'était utilisée que par 5 pages, et le volume d'accents manquants était surestimé
(beaucoup d'anglais, de marques et d'identifiants comptés à tort).

## Règles en place
- **Un seul en-tête** : `components/ui/PageHeader.vue`. Icône et titre viennent de
  `data/navigation.ts` ; la page ne fournit que son sous-titre et ses boutons.
  Exceptions voulues : Tableau de bord (accueil) et Mode WinPE (infos de l'environnement).
- **Un seul nom par fonction** : menu, titre de page, titre de route, recherche et onglet
  Diagnostic équivalent. Un test vérifie menu = titre de route.
- **Libellés en français**, sauf noms propres et mots d'atelier (Monitoring, Benchmark,
  Boot, Docker, Master Install).
- **Diagnostic** : « Boot (BCD) » et « Nettoyeur » sont dans « Outils & actions », car ils
  agissent sur le PC ; les autres groupes servent à lire. Les doublons menu / Diagnostic
  sont gardés, sous le même nom.
- **Onglets ouvrables par lien** `?tab=…` : `composables/usePageTab.ts`.
- **Accents** : corrigés dans l'interface, l'export TXT du scan, la bibliothèque de scripts,
  les libellés de sauvegarde et les messages winget.

## Note sur les accents
Dans `data/searchIndex.ts`, les **mots-clés** sont volontairement sans accents pour que
la recherche fonctionne quand on tape sans accent (« systeme », « reseau »). Les libellés
et descriptions, eux, sont accentués. Ne pas « corriger » les mots-clés.

Les autres chaînes sans accents restantes sont des **noms de fichiers** générés, des
**noms de commandes** Tauri, ou des termes **anglais** (produits, articles de la base de
connaissances) : à laisser.

## Reste à faire
1. Page Documentation : les paragraphes (`value:`) sont encore sans accents.
2. Recherche Ctrl+K : pages sans entrée : Monitoring, Mode turbo, Dépendances,
   Températures, Rapports statistiques, Espace disque, Gros fichiers, Doublons,
   Vérificateur de hash, Serveurs DNS, Analyseur WiFi, Scanner de ports, Docker, Profils,
   Mode WinPE ; et l'onglet Diagnostic « Dossiers ».
3. Contenu des fichiers de sauvegarde (`backup/collector/collectors.rs`) : textes sans
   accents, non touchés car `render.rs` relit une partie de ces sorties.
4. Bannières d'avertissement : composant commun `components/ui/NNotice.vue`
   (tons info / warning / danger / success). Migrées : Boot, Points de restauration,
   Fichier hosts, Pilotes. Restent à migrer, sans urgence : les encarts internes de
   quelques pages (Settings « beta », DNS « DoH », Assistant IA) et ceux déjà cohérents
   des panneaux Récupération / Clonage.
