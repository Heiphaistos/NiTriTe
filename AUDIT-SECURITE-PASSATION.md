# Passation — audit de sécurité du 2026-12-08

Branche : `security/audit-2026-12-08`. Créée par une session Claude à la demande de Momo.
Rapport complet et vue d'ensemble : projet Claude « GITHUB HEIPHAISTOS », docs `claude/audit-securite-github-2026-12-08.md` et `claude/passation-corrections-securite.md`.

**Rien n'a été compilé ni testé.** Les commits ne touchent que des lockfiles, des fichiers de config et de la doc. Avant de fusionner : build + tests.

## Fait sur cette branche

- base: main @ 7d45048
- npm audit fix [package-lock.json] rc=1:   npm audit fix
- npm audit fix [webpanel/package-lock.json] rc=0: found 0 vulnerabilities
- commit: fix(deps): npm audit fix (lockfile uniquement)
- cargo update [src-tauri/Cargo.lock] tentés=10 échecs=0 []
- cargo update [webpanel/agent/Cargo.lock] tentés=4 échecs=0 []
- commit: fix(deps): cargo update ciblé sur les crates vulnérables
- dependabot: déjà présent
- commit: docs: ajoute SECURITY.md

## Vulnérabilités de dépendances (OSV)

- Avant : 1 critiques, 2 hautes, 7 moyennes, 15 basses
- Après : 1 critiques, 0 hautes, 5 moyennes, 7 basses
- Critiques/hautes restantes : tauri-plugin-shell@2.0.0-webpanel

## Reste à faire ici

- **Historique public à purger (priorité haute, NON fait)** : le commit initial `35b746da` contient `logiciel/` (Hard Disk Sentinel Pro avec `HDSData/reg.dat` et numéros de série de disques, GetDataBack Pro, etc.). Cela réécrit `main` et tous les tags : à faire uniquement avec l'accord explicite de Momo.
  ```
  git clone --mirror https://github.com/Heiphaistos/NiTriTe && cd NiTriTe.git
  git filter-repo --path logiciel --invert-paths
  git push --force --mirror
  ```
  Ensuite : demander à GitHub Support de purger les objets orphelins, et recloner partout (les anciens clones réintroduiraient l'historique).
- `tauri-plugin-shell@2.0.0-webpanel` (critique selon OSV, `webpanel/agent/Cargo.lock`) : c'est très probablement une crate locale (comme `tauri 2.0.0-webpanel`), donc un faux positif par collision de nom. À confirmer en lisant `webpanel/agent/`.
- `npm audit fix` a échoué sur `package-lock.json` à la racine (rc=1) : relancer `npm audit` pour voir ce qui demande `--force`.
- Compiler et lancer les tests, puis ouvrir la PR vers la branche par défaut.
- Supprimer ce fichier avant la fusion.
