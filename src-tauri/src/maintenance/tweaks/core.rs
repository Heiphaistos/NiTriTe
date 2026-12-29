//! Réglages Windows réversibles — moteur repris de ForgeOpti (même catalogue,
//! même format JSON, mêmes règles).
//!
//! Principes :
//! - chaque réglage mémorise la valeur d'origine de ce qu'il touche (valeur de
//!   registre, tâche planifiée) ; l'annuler remet exactement l'état précédent ;
//! - plusieurs réglages peuvent toucher le même emplacement : l'origine n'est
//!   capturée qu'une fois et n'est restaurée que lorsque le dernier réglage qui
//!   la « réclame » est annulé ;
//! - l'état est écrit sur disque AVANT d'agir : un plantage reste annulable ;
//! - un échec en cours d'application défait ce qui vient d'être fait ;
//! - refus de modifier le démarrage d'un pilote de démarrage ou système ;
//! - chaque valeur écrite est relue : une écriture sans effet est un échec.
//!
//! Ce fichier ne dépend pas de Windows : l'accès au système passe par le trait
//! [`Sys`], ce qui permet de tester toute la logique avec un faux registre.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

// ── Modèle ────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Risk {
    #[serde(rename = "Sur")]
    Sur,
    #[serde(rename = "Modere")]
    Modere,
    #[serde(rename = "Avance")]
    Avance,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Op {
    /// Valeur de registre (couvre aussi les services : `…\Services\X\Start`).
    Reg { hive: String, key: String, name: String, kind: String, value: serde_json::Value },
    /// Tâche planifiée désactivée, remise dans son état d'origine à l'annulation.
    Task { path: String },
    /// Script PowerShell non observable : `revert` obligatoire.
    Cmd { apply: String, revert: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tweak {
    pub id: String,
    pub category: String,
    pub name: String,
    pub description: String,
    pub risk: Risk,
    #[serde(default)]
    pub reboot: bool,
    #[serde(default)]
    pub gaming: bool,
    #[serde(default, rename = "oneclick")]
    pub one_click: bool,
    pub ops: Vec<Op>,
    #[serde(default, rename = "minbuild")]
    pub min_build: u32,
    #[serde(default, rename = "maxbuild")]
    pub max_build: u32,
}

impl Tweak {
    pub fn fits_build(&self, build: u32) -> bool {
        // Build inconnu (0) : on ne masque rien plutôt que de tout masquer.
        build == 0 || (self.min_build <= build && (self.max_build == 0 || build <= self.max_build))
    }
}

/// Valeur de registre brute : type Windows + octets. Les origines sont gardées
/// sous cette forme pour être restaurées à l'identique, quel que soit le type
/// (binaire, multi-chaîne…).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawValue {
    pub vtype: u32,
    #[serde(with = "hex_bytes")]
    pub bytes: Vec<u8>,
}

pub const REG_SZ: u32 = 1;
pub const REG_EXPAND_SZ: u32 = 2;
pub const REG_BINARY: u32 = 3;
pub const REG_DWORD: u32 = 4;
pub const REG_MULTI_SZ: u32 = 7;
pub const REG_QWORD: u32 = 11;

mod hex_bytes {
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(b: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&b.iter().map(|x| format!("{x:02x}")).collect::<String>())
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(d)?;
        if s.len() % 2 != 0 {
            return Err(serde::de::Error::custom("hexadécimal de longueur impaire"));
        }
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(serde::de::Error::custom))
            .collect()
    }
}

fn utf16_bytes(s: &str) -> Vec<u8> {
    s.encode_utf16().chain(std::iter::once(0)).flat_map(|u| u.to_le_bytes()).collect()
}

fn utf16_string(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&units).trim_end_matches('\0').to_string()
}

impl RawValue {
    /// Valeur à écrire pour un réglage du catalogue.
    pub fn from_catalog(kind: &str, value: &serde_json::Value) -> Result<RawValue, String> {
        match kind {
            // Le catalogue stocke les DWord signés ou non : on garde les 32 bits de poids faible.
            "DWord" => {
                let n = value.as_i64().or_else(|| value.as_u64().map(|u| u as i64))
                    .ok_or_else(|| format!("valeur DWord invalide : {value}"))?;
                Ok(RawValue { vtype: REG_DWORD, bytes: (n as u32).to_le_bytes().to_vec() })
            }
            "QWord" => {
                let n = value.as_i64().map(|i| i as u64).or_else(|| value.as_u64())
                    .ok_or_else(|| format!("valeur QWord invalide : {value}"))?;
                Ok(RawValue { vtype: REG_QWORD, bytes: n.to_le_bytes().to_vec() })
            }
            "String" | "ExpandString" => {
                let s = value.as_str().ok_or_else(|| format!("valeur {kind} invalide : {value}"))?;
                Ok(RawValue { vtype: if kind == "String" { REG_SZ } else { REG_EXPAND_SZ }, bytes: utf16_bytes(s) })
            }
            other => Err(format!("type de valeur non géré : {other}")),
        }
    }

    /// Même valeur ? Les chaînes sont comparées décodées (le zéro final varie).
    pub fn same_as(&self, other: &RawValue) -> bool {
        if self.vtype != other.vtype {
            return false;
        }
        match self.vtype {
            REG_SZ | REG_EXPAND_SZ => utf16_string(&self.bytes) == utf16_string(&other.bytes),
            _ => self.bytes == other.bytes,
        }
    }

    /// Affichage lisible pour la relecture avant application.
    pub fn display(&self) -> String {
        match self.vtype {
            REG_DWORD if self.bytes.len() >= 4 => {
                u32::from_le_bytes([self.bytes[0], self.bytes[1], self.bytes[2], self.bytes[3]]).to_string()
            }
            REG_QWORD if self.bytes.len() >= 8 => {
                let mut b = [0u8; 8];
                b.copy_from_slice(&self.bytes[..8]);
                u64::from_le_bytes(b).to_string()
            }
            REG_SZ | REG_EXPAND_SZ => format!("« {} »", utf16_string(&self.bytes)),
            REG_MULTI_SZ => format!("« {} »", utf16_string(&self.bytes).replace('\0', " | ")),
            REG_BINARY => format!("binaire, {} octet(s)", self.bytes.len()),
            t => format!("type {t}, {} octet(s)", self.bytes.len()),
        }
    }
}

// ── Accès au système ──────────────────────────────────────────────────────────

pub trait Sys {
    fn reg_get(&self, hive: &str, key: &str, name: &str) -> Result<Option<RawValue>, String>;
    fn reg_set(&self, hive: &str, key: &str, name: &str, value: &RawValue) -> Result<(), String>;
    fn reg_delete(&self, hive: &str, key: &str, name: &str) -> Result<(), String>;
    /// État d'une tâche planifiée (« Ready », « Disabled »…), `None` si elle n'existe pas.
    fn task_state(&self, path: &str) -> Result<Option<String>, String>;
    fn task_set_enabled(&self, path: &str, enabled: bool) -> Result<(), String>;
    /// Exécute un script ; `Err` si le code de sortie n'est pas 0.
    fn ps(&self, script: &str) -> Result<String, String>;
}

// ── Catalogue ─────────────────────────────────────────────────────────────────

/// Met les clés d'objet en minuscules : le catalogue ForgeOpti est lu sans
/// tenir compte de la casse (on y trouve `minBuild` comme `MinBuild`).
fn lower_keys(v: serde_json::Value) -> serde_json::Value {
    match v {
        serde_json::Value::Object(m) => serde_json::Value::Object(
            m.into_iter().map(|(k, v)| (k.to_lowercase(), lower_keys(v))).collect(),
        ),
        serde_json::Value::Array(a) => serde_json::Value::Array(a.into_iter().map(lower_keys).collect()),
        other => other,
    }
}

/// Les commandes du catalogue ForgeOpti gardent leurs marqueurs d'annulation
/// (« cette application était installée ») sous `%ProgramData%\ForgeOpti`, donc
/// sur le PC du client. NiTriTe ne laisse rien chez le client : ces chemins
/// sont redirigés vers son propre dossier de données (`$env:NITRITE_DATA`).
pub fn relocate_markers(script: &str) -> String {
    const FROM: &str = "$env:programdata\\forgeopti";
    let lower = script.to_lowercase();
    let mut out = String::with_capacity(script.len());
    let mut i = 0;
    while let Some(pos) = lower[i..].find(FROM) {
        out.push_str(&script[i..i + pos]);
        out.push_str("$env:NITRITE_DATA\\marqueurs");
        i += pos + FROM.len();
    }
    out.push_str(&script[i..]);
    out
}

/// Lit un fichier de catalogue. Les valeurs de registre ne sont pas touchées
/// par `lower_keys` : seules les clés JSON le sont.
pub fn parse_catalog_file(name: &str, json: &str) -> Result<Vec<Tweak>, String> {
    let json = json.trim_start_matches('\u{feff}');
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("{name} : {e}"))?;
    let mut tweaks: Vec<Tweak> = serde_json::from_value(lower_keys(v)).map_err(|e| format!("{name} : {e}"))?;
    for t in &mut tweaks {
        for op in &mut t.ops {
            if let Op::Cmd { apply, revert } = op {
                *apply = relocate_markers(apply);
                *revert = relocate_markers(revert);
            }
        }
    }
    Ok(tweaks)
}

/// Contrôles de cohérence d'un catalogue complet. Un catalogue invalide n'est
/// jamais chargé à moitié.
pub fn validate_catalog(all: &[Tweak]) -> Result<(), String> {
    let mut seen = HashSet::new();
    for t in all {
        if !seen.insert(t.id.as_str()) {
            return Err(format!("identifiant de réglage en double : {}", t.id));
        }
        if t.ops.is_empty() {
            return Err(format!("{} : aucune opération", t.id));
        }
        if t.risk == Risk::Avance && t.one_click {
            return Err(format!("{} : un réglage avancé ne peut pas être dans le 1 clic", t.id));
        }
        for op in &t.ops {
            match op {
                Op::Reg { hive, key, kind, value, .. } => {
                    if hive != "HKLM" && hive != "HKCU" {
                        return Err(format!("{} : ruche non gérée {hive}", t.id));
                    }
                    if key.trim().is_empty() {
                        return Err(format!("{} : clé de registre vide", t.id));
                    }
                    RawValue::from_catalog(kind, value).map_err(|e| format!("{} : {e}", t.id))?;
                }
                Op::Task { path } => {
                    if !path.starts_with('\\') || path.ends_with('\\') {
                        return Err(format!("{} : chemin de tâche invalide {path}", t.id));
                    }
                }
                Op::Cmd { apply, revert } => {
                    if apply.trim().is_empty() || revert.trim().is_empty() {
                        return Err(format!("{} : commande sans annulation", t.id));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Catalogue embarqué : les fichiers de ForgeOpti, tels quels (un par catégorie),
/// plus `nitrite.json`.
const CATALOG_FILES: &[(&str, &str)] = &[
    ("alimentation.json", include_str!("catalog/alimentation.json")),
    ("confidentialite.json", include_str!("catalog/confidentialite.json")),
    ("debloat-apps.json", include_str!("catalog/debloat-apps.json")),
    ("demarrage.json", include_str!("catalog/demarrage.json")),
    ("edge-onedrive.json", include_str!("catalog/edge-onedrive.json")),
    ("explorateur.json", include_str!("catalog/explorateur.json")),
    ("fonctionnalites.json", include_str!("catalog/fonctionnalites.json")),
    ("gaming.json", include_str!("catalog/gaming.json")),
    ("gpu-gaming.json", include_str!("catalog/gpu-gaming.json")),
    ("ia-copilot.json", include_str!("catalog/ia-copilot.json")),
    ("import-atlas.json", include_str!("catalog/import-atlas.json")),
    ("import-fluent.json", include_str!("catalog/import-fluent.json")),
    ("import-revios.json", include_str!("catalog/import-revios.json")),
    ("import-winscript.json", include_str!("catalog/import-winscript.json")),
    ("interface.json", include_str!("catalog/interface.json")),
    ("menu-contextuel.json", include_str!("catalog/menu-contextuel.json")),
    ("mises-a-jour.json", include_str!("catalog/mises-a-jour.json")),
    // Réglages propres à NiTriTe (repris de ses anciens boutons sans retour arrière).
    ("nitrite.json", include_str!("catalog/nitrite.json")),
    ("performance.json", include_str!("catalog/performance.json")),
    ("reseau.json", include_str!("catalog/reseau.json")),
    ("securite.json", include_str!("catalog/securite.json")),
    ("services.json", include_str!("catalog/services.json")),
    ("telemetrie.json", include_str!("catalog/telemetrie.json")),
    ("windows10.json", include_str!("catalog/windows10.json")),
];

/// Catalogue complet, lu et validé une seule fois.
pub fn catalog() -> &'static Result<Vec<Tweak>, String> {
    static CATALOG: std::sync::OnceLock<Result<Vec<Tweak>, String>> = std::sync::OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut all = Vec::new();
        for (name, json) in CATALOG_FILES {
            all.extend(parse_catalog_file(name, json)?);
        }
        validate_catalog(&all)?;
        Ok(all)
    })
}

// ── Réglages protégés des profils ─────────────────────────────────────────────

/// Jamais touchés par un profil ni par le 1 clic : impression, Bluetooth,
/// découverte réseau et partages, mises à jour et protection de Windows.
const PROTECTED_IDS: &[&str] = &[
    "svc.spooler", "feat.printing-xpsservices-features", "feat.printing-foundation-internetprinting-client",
    "feat.printing-foundation-lprportmonitor", "feat.cap-faxscan", "feat.cap-xpsviewer",
    "svc.bluetooth", "revi.permissions-peripheriques-refuses", "ws.applis-refuser-radios",
    "svc.ssdp-upnp", "svc.lltd", "atlas.svc-decouverte-reseau", "atlas.anonyme-partages",
    "ws.maj-pause-etendue", "ws.maj-fonctionnalites-differees", "ws.maj-connexion-limitee",
    "maj.differer-fonctionnalites", "maj.differer-qualite-7j", "maj.notifier-avant-telechargement",
    "maj.msrt-exclu", "secu.defender-analyse-planifiee-off",
];

const VITAL_SERVICES: &[&str] = &[
    "spooler", "printnotify", "printworkflowusersvc", "bthserv", "bthavctpsvc", "btagservice",
    "bluetoothusersvc", "ssdpsrv", "upnphost", "fdrespub", "fdphost", "lanmanserver",
    "lanmanworkstation", "wuauserv", "usosvc", "waasmedicsvc", "windefend", "wscsvc", "mpssvc", "bfe",
];

/// Le texte cite-t-il un service vital en mot entier ?
fn mentions_vital_service(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|word| VITAL_SERVICES.contains(&word))
}

pub fn is_protected(t: &Tweak) -> bool {
    PROTECTED_IDS.contains(&t.id.as_str())
        || t.ops.iter().any(|op| match op {
            Op::Reg { key, .. } => key.to_lowercase().contains("\\services\\") && mentions_vital_service(key),
            Op::Cmd { apply, .. } => mentions_vital_service(apply),
            Op::Task { .. } => false,
        })
}

fn is_privacy(t: &Tweak) -> bool {
    matches!(t.category.as_str(), "Confidentialité" | "Télémétrie" | "IA et Copilot")
}

/// Présélection d'un profil. Ce n'est qu'une sélection : rien n'est appliqué.
/// Aucun profil ne contient de réglage protégé, ni de réglage avancé.
pub fn preset<'a>(name: &str, all: &'a [Tweak]) -> Vec<&'a Tweak> {
    let ok: Vec<&Tweak> = all.iter().filter(|t| !is_protected(t)).collect();
    let gaming = |t: &&Tweak| t.gaming && t.risk != Risk::Avance;
    let office = |t: &&Tweak| t.risk == Risk::Sur && !t.gaming && (t.one_click || is_privacy(t));
    match name {
        "oneclick" => ok.into_iter().filter(|t| t.one_click && t.risk != Risk::Avance).collect(),
        "gaming" => ok.into_iter().filter(gaming).collect(),
        "bureautique" => ok.into_iter().filter(office).collect(),
        "hybride" => ok.into_iter().filter(|t| office(t) || gaming(t)).collect(),
        "confidentialite" => ok.into_iter().filter(|t| is_privacy(t) && t.risk == Risk::Sur).collect(),
        _ => Vec::new(),
    }
}

// ── État persistant ───────────────────────────────────────────────────────────

/// Instantané d'un emplacement avant la première modification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snap {
    pub exists: bool,
    /// Valeur de registre d'origine (si `exists`).
    #[serde(default)]
    pub value: Option<RawValue>,
    /// Tâche planifiée : était-elle déjà désactivée ?
    #[serde(default)]
    pub task_disabled: Option<bool>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct State {
    /// Réglages appliqués par NiTriTe sur ce PC.
    #[serde(default)]
    pub applied: BTreeMap<String, bool>,
    /// Valeur d'origine de chaque emplacement (la première prise gagne).
    #[serde(default)]
    pub origins: BTreeMap<String, Snap>,
    /// Réglages qui « réclament » chaque emplacement.
    #[serde(default)]
    pub claims: BTreeMap<String, Vec<String>>,
}

fn loc(op: &Op) -> Option<String> {
    match op {
        Op::Reg { hive, key, name, .. } => Some(format!("reg|{hive}|{key}|{name}").to_lowercase()),
        Op::Task { path } => Some(format!("task|{path}").to_lowercase()),
        Op::Cmd { .. } => None,
    }
}

const SERVICES_PREFIX: &str = "system\\currentcontrolset\\services\\";

pub struct Engine<S: Sys> {
    pub sys: S,
    state_file: PathBuf,
    state: State,
}

impl<S: Sys> Engine<S> {
    /// Ouvre l'état. Un fichier illisible n'est jamais écrasé : on tente la
    /// copie `.bak`, sinon on le met de côté et on repart à vide.
    pub fn open(sys: S, state_file: &Path) -> Engine<S> {
        Engine { sys, state_file: state_file.to_path_buf(), state: load_state(state_file) }
    }

    pub fn is_applied(&self, id: &str) -> bool {
        self.state.applied.contains_key(id)
    }

    pub fn applied_ids(&self) -> Vec<String> {
        self.state.applied.keys().cloned().collect()
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    fn save(&self) -> Result<(), String> {
        save_state(&self.state_file, &self.state)
    }

    fn capture(&self, op: &Op) -> Result<Snap, String> {
        match op {
            Op::Reg { hive, key, name, .. } => {
                let v = self.sys.reg_get(hive, key, name)?;
                Ok(Snap { exists: v.is_some(), value: v, task_disabled: None })
            }
            Op::Task { path } => {
                let s = self.sys.task_state(path)?;
                Ok(Snap { exists: s.is_some(), value: None, task_disabled: Some(s.as_deref() == Some("Disabled")) })
            }
            Op::Cmd { .. } => Ok(Snap { exists: false, value: None, task_disabled: None }),
        }
    }

    /// Refuse de changer le démarrage d'un pilote de DÉMARRAGE (0) ou SYSTÈME
    /// (1) : le désactiver peut empêcher Windows de démarrer.
    fn guard_boot_driver(&self, op: &Op) -> Result<(), String> {
        let Op::Reg { hive, key, name, kind, value } = op else { return Ok(()) };
        let lower = key.to_lowercase();
        if hive != "HKLM" || !name.eq_ignore_ascii_case("Start") || !lower.starts_with(SERVICES_PREFIX) {
            return Ok(());
        }
        let Some(current) = self.sys.reg_get(hive, key, name)? else { return Ok(()) };
        if current.vtype != REG_DWORD || current.bytes.len() < 4 {
            return Ok(());
        }
        let cur = u32::from_le_bytes([current.bytes[0], current.bytes[1], current.bytes[2], current.bytes[3]]);
        let target = RawValue::from_catalog(kind, value)?;
        if (cur == 0 || cur == 1) && !target.same_as(&current) {
            return Err(format!(
                "Refus : « {} » est un pilote de démarrage ou système, le désactiver peut empêcher Windows de démarrer.",
                &key[SERVICES_PREFIX.len()..]
            ));
        }
        Ok(())
    }

    fn do_op(&self, op: &Op) -> Result<(), String> {
        match op {
            Op::Reg { hive, key, name, kind, value } => {
                self.guard_boot_driver(op)?;
                let target = RawValue::from_catalog(kind, value)?;
                self.sys.reg_set(hive, key, name, &target)?;
                // Relecture : une écriture « réussie » mais sans effet (clé
                // protégée par Windows) ne doit pas être annoncée appliquée.
                match self.sys.reg_get(hive, key, name)? {
                    Some(now) if now.same_as(&target) => Ok(()),
                    Some(now) => Err(format!("{hive}\\{key}\\{name} : valeur relue {} au lieu de {}", now.display(), target.display())),
                    None => Err(format!("{hive}\\{key}\\{name} : valeur absente après écriture")),
                }
            }
            Op::Task { path } => {
                // Tâche absente sur cette édition de Windows : rien à désactiver.
                if self.sys.task_state(path)?.is_some() {
                    self.sys.task_set_enabled(path, false)?;
                    if self.sys.task_state(path)?.as_deref() != Some("Disabled") {
                        return Err(format!("tâche {path} : toujours active après désactivation"));
                    }
                }
                Ok(())
            }
            Op::Cmd { apply, .. } => self.sys.ps(apply).map(|_| ()),
        }
    }

    fn release(&mut self, op: &Op, id: &str) {
        if let Some(l) = loc(op) {
            let empty = match self.state.claims.get_mut(&l) {
                Some(c) => {
                    c.retain(|x| x != id);
                    c.is_empty()
                }
                None => false,
            };
            // Plus personne ne réclame l'emplacement et rien n'y a été écrit :
            // l'origine capturée n'a plus lieu d'être gardée.
            if empty {
                self.state.claims.remove(&l);
                self.state.origins.remove(&l);
            }
        }
    }

    fn undo(&mut self, op: &Op, id: &str) -> Result<(), String> {
        if let Op::Cmd { revert, .. } = op {
            return self.sys.ps(revert).map(|_| ());
        }
        let Some(l) = loc(op) else { return Ok(()) };
        let Some(claims) = self.state.claims.get_mut(&l) else { return Ok(()) };
        let before = claims.len();
        claims.retain(|x| x != id);
        if claims.len() == before {
            return Ok(()); // déjà libéré
        }
        if !claims.is_empty() {
            return Ok(()); // un autre réglage actif touche encore cet emplacement
        }
        let Some(snap) = self.state.origins.get(&l).cloned() else {
            self.state.claims.remove(&l);
            return Ok(());
        };
        let restored = match op {
            Op::Reg { hive, key, name, .. } => match (&snap.exists, &snap.value) {
                (true, Some(v)) => self.sys.reg_set(hive, key, name, v),
                _ => self.sys.reg_delete(hive, key, name),
            },
            Op::Task { path } => {
                if snap.exists && snap.task_disabled == Some(false) {
                    self.sys.task_set_enabled(path, true)
                } else {
                    Ok(())
                }
            }
            Op::Cmd { .. } => Ok(()),
        };
        match restored {
            Ok(()) => {
                self.state.claims.remove(&l);
                self.state.origins.remove(&l);
                Ok(())
            }
            Err(e) => {
                // La restauration a échoué : on garde l'origine et la
                // réclamation pour pouvoir réessayer, sans rien perdre.
                self.state.claims.entry(l).or_default().push(id.to_string());
                Err(e)
            }
        }
    }

    /// Applique un réglage. Sans effet s'il l'est déjà.
    pub fn apply(&mut self, t: &Tweak) -> Result<(), String> {
        if self.is_applied(&t.id) {
            return Ok(());
        }
        for op in &t.ops {
            if let Op::Cmd { revert, .. } = op {
                if revert.trim().is_empty() {
                    return Err(format!("{} : commande sans annulation", t.id));
                }
            }
            // Refus avant toute écriture : rien n'est entamé.
            self.guard_boot_driver(op)?;
        }
        for op in &t.ops {
            if let Some(l) = loc(op) {
                if !self.state.origins.contains_key(&l) {
                    let snap = self.capture(op)?;
                    self.state.origins.insert(l.clone(), snap);
                }
                let c = self.state.claims.entry(l).or_default();
                if !c.iter().any(|x| x == &t.id) {
                    c.push(t.id.clone());
                }
            }
        }
        self.state.applied.insert(t.id.clone(), true);
        self.save()?; // persisté AVANT d'agir : un plantage reste annulable

        let mut done = 0usize;
        let mut failure: Option<String> = None;
        for op in &t.ops {
            match self.do_op(op) {
                Ok(()) => done += 1,
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            }
        }
        let Some(err) = failure else { return Ok(()) };

        // Échec : on défait ce qui a été fait, y compris l'opération en échec
        // si elle touche un emplacement (elle a pu écrire avant d'échouer à la
        // relecture), puis on libère les suivantes.
        let failed_has_loc = t.ops.get(done).map(|o| loc(o).is_some()).unwrap_or(false);
        let undo_upto = if failed_has_loc { done + 1 } else { done };
        let mut rollback_errors = Vec::new();
        for i in (0..undo_upto.min(t.ops.len())).rev() {
            if let Err(e) = self.undo(&t.ops[i], &t.id) {
                rollback_errors.push(e);
            }
        }
        for op in t.ops.iter().skip(undo_upto) {
            self.release(op, &t.id);
        }
        if rollback_errors.is_empty() {
            self.state.applied.remove(&t.id);
            let _ = self.save();
            Err(err)
        } else {
            // Retour arrière incomplet : le réglage reste marqué appliqué pour
            // pouvoir être annulé de nouveau plus tard.
            let _ = self.save();
            Err(format!("{err} — retour arrière incomplet : {}", rollback_errors.join(" | ")))
        }
    }

    /// Annule : registre et tâches d'abord (sûr), puis commandes. Si une étape
    /// échoue, le réglage reste « appliqué » pour pouvoir réessayer.
    pub fn revert(&mut self, t: &Tweak) -> Result<(), String> {
        if !self.is_applied(&t.id) {
            return Ok(());
        }
        let mut errs = Vec::new();
        for op in t.ops.iter().rev().filter(|o| !matches!(o, Op::Cmd { .. })) {
            if let Err(e) = self.undo(op, &t.id) {
                errs.push(e);
            }
        }
        for op in t.ops.iter().rev().filter(|o| matches!(o, Op::Cmd { .. })) {
            if let Err(e) = self.undo(op, &t.id) {
                errs.push(e);
            }
        }
        if !errs.is_empty() {
            let _ = self.save();
            return Err(errs.join(" | "));
        }
        self.state.applied.remove(&t.id);
        self.save()
    }

    /// Toutes les valeurs de registre du réglage sont-elles déjà en place ?
    /// `None` si le réglage n'a aucune valeur de registre à observer.
    pub fn reg_in_place(&self, t: &Tweak) -> Option<bool> {
        let mut any = false;
        for op in &t.ops {
            if let Op::Reg { hive, key, name, kind, value } = op {
                any = true;
                let Ok(target) = RawValue::from_catalog(kind, value) else { return Some(false) };
                match self.sys.reg_get(hive, key, name) {
                    Ok(Some(now)) if now.same_as(&target) => {}
                    _ => return Some(false),
                }
            }
        }
        any.then_some(true)
    }
}

fn load_state(file: &Path) -> State {
    let bak = PathBuf::from(format!("{}.bak", file.display()));
    for p in [file.to_path_buf(), bak] {
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        match serde_json::from_str::<State>(&text) {
            Ok(s) => return s,
            Err(_) => {
                // Jamais écrasé : il contient peut-être des valeurs d'origine.
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let _ = std::fs::rename(&p, format!("{}.corrompu-{stamp}", p.display()));
            }
        }
    }
    State::default()
}

/// Écriture atomique : un plantage en plein enregistrement ne corrompt jamais
/// l'état, qui contient les valeurs d'origine.
fn save_state(file: &Path, state: &State) -> Result<(), String> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("dossier d'état : {e}"))?;
    }
    let tmp = PathBuf::from(format!("{}.tmp", file.display()));
    let json = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, json).map_err(|e| format!("écriture de l'état : {e}"))?;
    if file.exists() {
        let _ = std::fs::copy(file, format!("{}.bak", file.display()));
    }
    std::fs::rename(&tmp, file).map_err(|e| format!("écriture de l'état : {e}"))
}

#[cfg(test)]
#[path = "core_tests.rs"]
mod tests;
