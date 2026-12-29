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

Les marqueurs d'annulation des commandes (`%ProgramData%\ForgeOpti\…` dans
ForgeOpti) sont redirigés au chargement vers le dossier de données de NiTriTe
(`$env:NITRITE_DATA`), et l'état (valeurs d'origine) est rangé au même endroit :
`config\machines\<identifiant du PC>\reglages\`, à côté de NiTriTe. Rien n'est
écrit sur le PC du client.
