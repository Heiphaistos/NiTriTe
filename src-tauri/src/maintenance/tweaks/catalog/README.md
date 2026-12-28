# Catalogue des réglages Windows réversibles

Ces fichiers sont copiés tels quels depuis ForgeOpti
(`src/ForgeOpti.Core/Catalog/*.json`, version 0.11.0), sauf `nitrite.json`,
propre à NiTriTe.

Pour suivre une nouvelle version de ForgeOpti :

1. recopier ses `*.json` ici (ne pas toucher à `nitrite.json`) ;
2. si un fichier a été ajouté ou retiré, mettre à jour la liste `CATALOG_FILES`
   dans `../core.rs` ;
3. lancer `cargo test --lib tweaks` : le test `embedded_catalog_loads_and_is_valid`
   refuse un identifiant en double, une commande sans annulation, un type de
   valeur inconnu ou un réglage avancé placé dans le 1 clic.

Les marqueurs de suppression d'applications restent sous
`%ProgramData%\ForgeOpti\` : les deux outils reconnaissent ainsi ce que l'autre
a retiré. L'état de NiTriTe (valeurs d'origine) est dans
`%ProgramData%\NiTriTe\reglages\etat.json`.
