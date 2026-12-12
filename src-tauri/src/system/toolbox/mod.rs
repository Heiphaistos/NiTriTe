//! toolbox — petits outils Windows (gros dossiers, doublons, réparation d'extensions…).
//! Chaque outil vit dans son fichier (≤ 500 lignes) ; ce module ne fait que les exposer.
pub mod any2ico;
pub mod devices;
pub mod power;
pub mod disk_health;
pub mod sync;
pub mod duplicates;
pub mod ext_fixer;
#[cfg(windows)]
pub mod netapi;
#[cfg(windows)]
pub mod user_manager;
pub mod heavy_folders;
pub mod wau;
pub(crate) mod util;
#[cfg(all(test, windows))]
mod sandbox_tests;
