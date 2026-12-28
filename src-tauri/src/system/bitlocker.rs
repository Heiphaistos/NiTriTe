//! BitLocker : état des volumes et clés de récupération.
//!
//! Source unique pour le scan, le rapport de diagnostic et la sauvegarde.
//! Avant, trois scripts différents lisaient BitLocker, chacun avec ses
//! défauts : une seule clé gardée par volume, identifiant de clé absent,
//! sortie JSON brute, et « aucun volume BitLocker » affiché aussi quand la
//! lecture avait échoué.
//!
//! Règles :
//! - toutes les clés de récupération de chaque volume sont exportées, avec
//!   leur identifiant (c'est lui que Windows affiche à l'écran de récupération
//!   pour dire quelle clé saisir) ;
//! - chaque clé est contrôlée (48 chiffres, 8 blocs de 6, chaque bloc
//!   multiple de 11 et inférieur à 720 896 — la règle de BitLocker lui-même) ;
//!   une clé qui échoue au contrôle est exportée telle quelle mais signalée ;
//! - une lecture impossible est dite comme telle, jamais confondue avec
//!   « pas de chiffrement ».

use serde::Serialize;

#[derive(Debug, Clone, Serialize, Default, PartialEq, Eq)]
pub struct RecoveryKey {
    /// Identifiant du protecteur, accolades comprises : `{XXXXXXXX-XXXX-…}`.
    pub id: String,
    /// Clé de récupération : 48 chiffres en 8 blocs séparés par des tirets.
    pub password: String,
    /// La clé respecte le format et les contrôles de BitLocker.
    pub valid: bool,
}

#[derive(Debug, Clone, Serialize, Default, PartialEq, Eq)]
pub struct BitlockerVolumeInfo {
    /// Point de montage, ex. `C:`.
    pub mount: String,
    /// `OperatingSystem`, `Data`… vide si inconnu.
    pub volume_type: String,
    /// `FullyEncrypted`, `FullyDecrypted`, `EncryptionInProgress`… vide si inconnu.
    pub volume_status: String,
    /// `On`, `Off`, `Unknown` ; vide si inconnu.
    pub protection_status: String,
    /// `Unlocked`, `Locked` ; vide si inconnu.
    pub lock_status: String,
    /// `None` si la valeur n'a pas pu être lue.
    pub encryption_percent: Option<u32>,
    pub encryption_method: String,
    /// Types de protecteurs présents (`Tpm`, `RecoveryPassword`, `Password`…).
    pub protectors: Vec<String>,
    pub recovery_keys: Vec<RecoveryKey>,
}

#[derive(Debug, Clone, Serialize, Default, PartialEq, Eq)]
pub struct BitlockerReport {
    /// La lecture a réussi (même si aucun volume n'est chiffré).
    pub read_ok: bool,
    /// Origine des données : `Get-BitLockerVolume` ou `manage-bde`.
    pub source: String,
    /// Raison de l'échec ou avertissement, vide sinon.
    pub error: String,
    pub volumes: Vec<BitlockerVolumeInfo>,
}

/// Contrôle d'une clé de récupération BitLocker.
pub fn recovery_password_valid(password: &str) -> bool {
    let blocks: Vec<&str> = password.trim().split('-').collect();
    blocks.len() == 8
        && blocks.iter().all(|b| {
            b.len() == 6
                && b.bytes().all(|c| c.is_ascii_digit())
                && b.parse::<u32>().map(|n| n % 11 == 0 && n < 720_896).unwrap_or(false)
        })
}

/// Met en forme et contrôle une clé saisie à la main (avec tirets, espaces, ou
/// d'un bloc) avant de la donner à `manage-bde`. En cas d'erreur, dit laquelle :
/// une clé recopiée depuis un papier a presque toujours un seul bloc faux.
pub fn check_recovery_password(input: &str) -> Result<String, String> {
    let digits: String = input.chars().filter(|c| c.is_ascii_digit()).collect();
    if input.chars().any(|c| !(c.is_ascii_digit() || c == '-' || c.is_whitespace())) {
        return Err("La clé de récupération ne contient que des chiffres (48, en 8 blocs de 6).".into());
    }
    if digits.len() != 48 {
        return Err(format!("La clé de récupération fait 48 chiffres (8 blocs de 6) : {} saisi(s).", digits.len()));
    }
    let blocks: Vec<&str> = (0..8).map(|i| &digits[i * 6..i * 6 + 6]).collect();
    for (i, b) in blocks.iter().enumerate() {
        let n: u32 = b.parse().unwrap_or(u32::MAX);
        if n % 11 != 0 || n >= 720_896 {
            return Err(format!("Bloc {} de la clé (« {b} ») invalide : vérifiez la saisie de ce bloc.", i + 1));
        }
    }
    Ok(blocks.join("-"))
}

/// Extrait les couples (identifiant, clé) de la sortie de
/// `manage-bde -protectors -get X:`. Indépendant de la langue : seuls les
/// identifiants `{GUID}` et les clés à 48 chiffres sont reconnus, chaque clé
/// étant rattachée au dernier identifiant qui la précède.
pub fn parse_manage_bde_protectors(text: &str) -> Vec<RecoveryKey> {
    let mut keys = Vec::new();
    let mut last_id = String::new();
    for line in text.lines() {
        if let Some(id) = find_guid(line) {
            last_id = id;
        }
        if let Some(pw) = find_recovery_password(line) {
            if !keys.iter().any(|k: &RecoveryKey| k.password == pw) {
                keys.push(RecoveryKey { id: std::mem::take(&mut last_id), valid: recovery_password_valid(&pw), password: pw });
            }
        }
    }
    keys
}

/// Premier `{xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx}` de la ligne, en majuscules.
fn find_guid(line: &str) -> Option<String> {
    let start = line.find('{')?;
    let rest = &line[start..];
    let end = rest.find('}')?;
    let inner = &rest[1..end];
    let parts: Vec<&str> = inner.split('-').collect();
    let lens = [8, 4, 4, 4, 12];
    let ok = parts.len() == 5
        && parts.iter().zip(lens).all(|(p, l)| p.len() == l && p.bytes().all(|b| b.is_ascii_hexdigit()));
    ok.then(|| format!("{{{}}}", inner.to_uppercase()))
}

/// Première suite « 6 chiffres × 8, séparés par des tirets » de la ligne.
fn find_recovery_password(line: &str) -> Option<String> {
    const LEN: usize = 8 * 6 + 7;
    let b = line.as_bytes();
    if b.len() < LEN {
        return None;
    }
    'outer: for start in 0..=b.len() - LEN {
        // Pas au milieu d'un nombre plus long.
        if start > 0 && (b[start - 1].is_ascii_digit() || b[start - 1] == b'-') {
            continue;
        }
        for (i, c) in b[start..start + LEN].iter().enumerate() {
            let want_dash = i % 7 == 6;
            if want_dash != (*c == b'-') || (!want_dash && !c.is_ascii_digit()) {
                continue 'outer;
            }
        }
        if b.get(start + LEN).is_some_and(|c| c.is_ascii_digit() || *c == b'-') {
            continue;
        }
        return Some(line[start..start + LEN].to_string());
    }
    None
}

/// Interprète le JSON produit par [`PS_COLLECT`].
pub fn parse_ps_json(text: &str) -> BitlockerReport {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text.trim()) else {
        return BitlockerReport {
            read_ok: false,
            source: "Get-BitLockerVolume".into(),
            error: "Réponse de PowerShell illisible.".into(),
            volumes: vec![],
        };
    };
    let s = |x: &serde_json::Value| x.as_str().unwrap_or("").trim().to_string();
    let volumes = v["volumes"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|b| {
                    let prot = b["protectors"].as_array().cloned().unwrap_or_default();
                    let mut types: Vec<String> = Vec::new();
                    let mut keys: Vec<RecoveryKey> = Vec::new();
                    for p in &prot {
                        let t = s(&p["type"]);
                        if !t.is_empty() && !types.contains(&t) {
                            types.push(t);
                        }
                        let pw = s(&p["password"]);
                        if !pw.is_empty() {
                            keys.push(RecoveryKey { id: s(&p["id"]).to_uppercase(), valid: recovery_password_valid(&pw), password: pw });
                        }
                    }
                    BitlockerVolumeInfo {
                        mount: s(&b["mount"]),
                        volume_type: s(&b["type"]),
                        volume_status: s(&b["status"]),
                        protection_status: s(&b["protection"]),
                        lock_status: s(&b["lock"]),
                        encryption_percent: b["pct"].as_u64().map(|p| p.min(100) as u32),
                        encryption_method: s(&b["method"]),
                        protectors: types,
                        recovery_keys: keys,
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    BitlockerReport {
        read_ok: v["ok"].as_bool().unwrap_or(false),
        source: "Get-BitLockerVolume".into(),
        error: s(&v["error"]),
        volumes,
    }
}

/// Script de collecte : une seule passe, sortie JSON UTF-8.
pub const PS_COLLECT: &str = r#"
$OutputEncoding = [System.Text.Encoding]::UTF8; [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$out = @{ ok = $false; error = ''; volumes = @() }
try {
    $vols = @(Get-BitLockerVolume -ErrorAction Stop)
    $out.ok = $true
    $out.volumes = @($vols | ForEach-Object {
        $v = $_
        @{
            mount      = [string]$v.MountPoint
            type       = [string]$v.VolumeType
            status     = [string]$v.VolumeStatus
            protection = [string]$v.ProtectionStatus
            lock       = [string]$v.LockStatus
            pct        = if ($null -ne $v.EncryptionPercentage) { [int]$v.EncryptionPercentage } else { $null }
            method     = [string]$v.EncryptionMethod
            protectors = @($v.KeyProtector | ForEach-Object {
                @{ type = [string]$_.KeyProtectorType; id = [string]$_.KeyProtectorId; password = [string]$_.RecoveryPassword }
            })
        }
    })
} catch { $out.error = [string]$_.Exception.Message }
$out | ConvertTo-Json -Depth 6 -Compress
"#;

/// Lit l'état BitLocker de la machine.
#[cfg(target_os = "windows")]
pub fn collect() -> BitlockerReport {
    use crate::maintenance::commands::execute_system_command;

    let primary = execute_system_command(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", PS_COLLECT],
        90,
    )
    .map(|o| parse_ps_json(&o.stdout))
    .unwrap_or_else(|e| BitlockerReport {
        read_ok: false,
        source: "Get-BitLockerVolume".into(),
        error: e.to_string(),
        volumes: vec![],
    });
    if primary.read_ok {
        return primary;
    }

    // Repli : manage-bde volume par volume (module PowerShell BitLocker absent
    // — WinPE, éditions allégées). Seules les clés et leurs identifiants sont
    // extraits ; l'état détaillé n'est pas interprété car le texte est traduit.
    let letters: Vec<char> = crate::system::data_recovery::list_connected_disks()
        .into_iter()
        .filter(|d| d.disk_type == "Fixe" || d.disk_type == "Amovible")
        .filter_map(|d| crate::system::safe_copy::drive_letter(&d.letter))
        .collect();
    let mut volumes = Vec::new();
    let mut any_answer = false;
    for l in letters {
        let mount = format!("{l}:");
        let Ok(o) = execute_system_command("manage-bde", &["-protectors", "-get", &mount], 30) else { continue };
        if !o.success {
            continue;
        }
        any_answer = true;
        let keys = parse_manage_bde_protectors(&o.stdout);
        if !keys.is_empty() {
            volumes.push(BitlockerVolumeInfo {
                mount,
                protectors: vec!["RecoveryPassword".into()],
                recovery_keys: keys,
                ..Default::default()
            });
        }
    }
    if any_answer {
        BitlockerReport {
            read_ok: true,
            source: "manage-bde".into(),
            error: format!(
                "Module PowerShell BitLocker indisponible ({}). Clés lues avec manage-bde : l'état détaillé du chiffrement n'est pas disponible.",
                if primary.error.is_empty() { "raison inconnue" } else { &primary.error }
            ),
            volumes,
        }
    } else {
        BitlockerReport {
            read_ok: false,
            source: "aucune".into(),
            error: format!(
                "Lecture BitLocker impossible : {}. Les clés de récupération n'ont PAS pu être vérifiées — ne pas conclure à l'absence de chiffrement.",
                if primary.error.is_empty() { "ni Get-BitLockerVolume ni manage-bde n'ont répondu" } else { &primary.error }
            ),
            volumes: vec![],
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn collect() -> BitlockerReport {
    BitlockerReport { read_ok: false, source: "aucune".into(), error: "BitLocker n'existe que sous Windows.".into(), volumes: vec![] }
}

/// Un volume est-il chiffré ou en cours de chiffrement ?
pub fn is_encrypted(v: &BitlockerVolumeInfo) -> bool {
    !v.recovery_keys.is_empty()
        || v.protection_status.eq_ignore_ascii_case("On")
        || (!v.volume_status.is_empty() && !v.volume_status.eq_ignore_ascii_case("FullyDecrypted"))
}

/// Rapport texte pour les exports et la sauvegarde.
pub fn render_text(r: &BitlockerReport) -> String {
    let mut out = String::new();
    if !r.error.is_empty() {
        out.push_str(&format!("ATTENTION : {}\n\n", r.error));
    }
    if !r.read_ok {
        return out;
    }
    let encrypted: Vec<&BitlockerVolumeInfo> = r.volumes.iter().filter(|v| is_encrypted(v)).collect();
    if encrypted.is_empty() {
        out.push_str(&format!(
            "Aucun volume chiffré par BitLocker ({} volume(s) examiné(s), source : {}).\n",
            r.volumes.len(), r.source
        ));
        return out;
    }
    for v in encrypted {
        out.push_str(&format!("Volume {}", v.mount));
        if !v.volume_type.is_empty() {
            out.push_str(&format!(" ({})", v.volume_type));
        }
        out.push('\n');
        let or_unknown = |s: &str| if s.is_empty() { "inconnu".to_string() } else { s.to_string() };
        out.push_str(&format!("  État du chiffrement : {}\n", or_unknown(&v.volume_status)));
        out.push_str(&format!("  Protection          : {}\n", or_unknown(&v.protection_status)));
        out.push_str(&format!(
            "  Chiffré à           : {}\n",
            v.encryption_percent.map(|p| format!("{p} %")).unwrap_or_else(|| "inconnu".into())
        ));
        if !v.lock_status.is_empty() {
            out.push_str(&format!("  Verrouillage        : {}\n", v.lock_status));
        }
        if !v.encryption_method.is_empty() {
            out.push_str(&format!("  Méthode             : {}\n", v.encryption_method));
        }
        if !v.protectors.is_empty() {
            out.push_str(&format!("  Protecteurs         : {}\n", v.protectors.join(", ")));
        }
        if v.recovery_keys.is_empty() {
            out.push_str("  Clé de récupération : AUCUNE clé de récupération numérique sur ce volume.\n");
            out.push_str("                        Si le volume se verrouille, les données seront inaccessibles.\n");
        }
        for (i, k) in v.recovery_keys.iter().enumerate() {
            out.push_str(&format!("  Clé de récupération n° {}\n", i + 1));
            out.push_str(&format!(
                "    Identifiant : {}\n",
                if k.id.is_empty() { "inconnu" } else { &k.id }
            ));
            out.push_str(&format!("    Clé         : {}\n", k.password));
            out.push_str(&format!(
                "    Contrôle    : {}\n",
                if k.valid { "valide (48 chiffres, blocs conformes)" }
                else { "NON CONFORME — vérifier la clé à la main avec manage-bde -protectors -get" }
            ));
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_key_is_normalised_and_the_wrong_block_is_named() {
        let good = "000011-000022-000033-000044-000055-000066-000077-000088";
        assert_eq!(check_recovery_password(good).unwrap(), good);
        assert_eq!(check_recovery_password("000011 000022 000033 000044 000055 000066 000077 000088").unwrap(), good);
        assert_eq!(check_recovery_password(&good.replace('-', "")).unwrap(), good);
        let e = check_recovery_password("000011-000022-000034-000044-000055-000066-000077-000088").unwrap_err();
        assert!(e.contains("Bloc 3") && e.contains("000034"), "{e}");
        assert!(check_recovery_password("000011-000022").unwrap_err().contains("12 saisi"));
        assert!(check_recovery_password("00001A-000022-000033-000044-000055-000066-000077-000088").is_err());
        assert!(recovery_password_valid(&check_recovery_password(good).unwrap()));
    }

    // Clé de démonstration : chaque bloc est un multiple de 11 inférieur à 720 896.
    const KEY: &str = "000011-000022-110011-220022-330033-440044-550055-660066";

    #[test]
    fn valid_key_passes_and_altered_keys_fail() {
        assert!(recovery_password_valid(KEY));
        assert!(recovery_password_valid(&format!("  {KEY}\n")));
        assert!(!recovery_password_valid("000011-000022-110011-220022-330033-440044-550055"), "7 blocs");
        assert!(!recovery_password_valid("000012-000022-110011-220022-330033-440044-550055-660066"), "bloc non multiple de 11");
        assert!(!recovery_password_valid("720896-000022-110011-220022-330033-440044-550055-660066"), "bloc ≥ 720896");
        assert!(!recovery_password_valid("00011-000022-110011-220022-330033-440044-550055-660066"), "bloc de 5 chiffres");
        assert!(!recovery_password_valid("00001a-000022-110011-220022-330033-440044-550055-660066"));
        assert!(!recovery_password_valid(""));
        assert!(!recovery_password_valid("-"));
    }

    #[test]
    fn manage_bde_output_parsed_in_french_and_english() {
        let fr = format!(
            "Chiffrement de lecteur BitLocker : outil de configuration version 10.0.22621\r\n\
             Volume C: [Windows]\r\nTous les protecteurs de clés\r\n\r\n\
             \x20   TPM :\r\n      ID : {{11111111-2222-3333-4444-555555555555}}\r\n      Profil de validation PCR :\r\n        7, 11\r\n\r\n\
             \x20   Mot de passe numérique :\r\n      ID : {{aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee}}\r\n      Mot de passe :\r\n        {KEY}\r\n"
        );
        let keys = parse_manage_bde_protectors(&fr);
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].id, "{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}", "la clé est rattachée à SON identifiant, pas à celui du TPM");
        assert_eq!(keys[0].password, KEY);
        assert!(keys[0].valid);

        let en = format!("    Numerical Password:\n      ID: {{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}}\n      Password:\n        {KEY}\n");
        assert_eq!(parse_manage_bde_protectors(&en), keys);
    }

    #[test]
    fn several_keys_on_one_volume_are_all_kept() {
        let k2 = "000033-000044-000055-000066-000077-000088-000099-000110";
        let txt = format!("ID: {{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEE1}}\n {KEY}\nID: {{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEE2}}\n {k2}\n");
        let keys = parse_manage_bde_protectors(&txt);
        assert_eq!(keys.len(), 2);
        assert!(keys[0].id.ends_with("E1}") && keys[1].id.ends_with("E2}"));
        assert_eq!(keys[1].password, k2);
    }

    #[test]
    fn digit_runs_that_are_not_keys_are_ignored() {
        assert!(parse_manage_bde_protectors("Version 10.0.22621.1234 — 2024-01-15 12:00:00").is_empty());
        // 9 blocs : ce n'est pas une clé BitLocker.
        assert!(parse_manage_bde_protectors(&format!("{KEY}-123456")).is_empty());
        assert!(parse_manage_bde_protectors(&format!("9{KEY}")).is_empty());
        assert!(find_guid("pas de guid {ici}").is_none());
    }

    #[test]
    fn ps_json_is_mapped_without_inventing_values() {
        let json = format!(
            r#"{{"ok":true,"error":"","volumes":[
              {{"mount":"C:","type":"OperatingSystem","status":"FullyEncrypted","protection":"On","lock":"Unlocked","pct":100,"method":"XtsAes128",
                "protectors":[{{"type":"Tpm","id":"{{1}}","password":""}},{{"type":"RecoveryPassword","id":"{{aa}}","password":"{KEY}"}},{{"type":"RecoveryPassword","id":"{{bb}}","password":"123"}}]}},
              {{"mount":"D:","type":"Data","status":"FullyDecrypted","protection":"Off","lock":"Unlocked","pct":null,"method":"None","protectors":[]}}]}}"#
        );
        let r = parse_ps_json(&json);
        assert!(r.read_ok);
        assert_eq!(r.volumes.len(), 2);
        let c = &r.volumes[0];
        assert_eq!(c.protectors, vec!["Tpm", "RecoveryPassword"]);
        assert_eq!(c.recovery_keys.len(), 2, "toutes les clés, pas seulement la première");
        assert!(c.recovery_keys[0].valid && !c.recovery_keys[1].valid);
        assert_eq!(c.encryption_percent, Some(100));
        assert_eq!(r.volumes[1].encryption_percent, None, "valeur absente ≠ 0 %");
        assert!(is_encrypted(c) && !is_encrypted(&r.volumes[1]));

        let txt = render_text(&r);
        assert!(txt.contains(KEY) && txt.contains("{AA}") && txt.contains("NON CONFORME"));
        assert!(!txt.contains("Volume D:"), "les volumes non chiffrés n'encombrent pas le rapport");
    }

    #[test]
    fn failed_read_is_never_reported_as_no_encryption() {
        let r = parse_ps_json(r#"{"ok":false,"error":"Accès refusé","volumes":[]}"#);
        assert!(!r.read_ok);
        let txt = render_text(&r);
        assert!(txt.contains("Accès refusé"));
        assert!(!txt.contains("Aucun volume chiffré"));
        assert!(!parse_ps_json("pas du json").read_ok);

        let none = parse_ps_json(r#"{"ok":true,"error":"","volumes":[{"mount":"C:","status":"FullyDecrypted","protection":"Off","protectors":[]}]}"#);
        assert!(render_text(&none).contains("Aucun volume chiffré par BitLocker (1 volume(s) examiné(s)"));
    }
}
