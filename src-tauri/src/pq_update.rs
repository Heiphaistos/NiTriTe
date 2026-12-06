//! Couche post-quantique de la mise à jour (modèle commun, copié dans chaque appli Tauri).
//!
//! Le plugin Tauri vérifie l'installeur avec minisign (Ed25519). On ajoute une SECONDE signature, ML-DSA-65 (FIPS 204) :
//! `latest.json` porte un champ `pq_signature` = signature ML-DSA du message canonique ci-dessous (version, et pour chaque
//! plateforme : url + signature minisign de l'installeur). Une mise à jour n'est acceptée que si les DEUX tiennent : un
//! ordinateur quantique qui casserait Ed25519 ne peut pas forger de mise à jour (il changerait la signature minisign du
//! manifeste, donc invaliderait la signature ML-DSA). Signature faite en CI (scripts/sign-update-pq.mjs).
use base64::Engine;
use fips204::ml_dsa_65;
use fips204::traits::{SerDes, Verifier};
use serde_json::Value;

/// Clé publique ML-DSA-65 de cette appli (base64). La clé privée est le secret CI `UPDATE_SIGNING_KEY_PQ`.
const PUBLIC_KEY_B64: &str = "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";
/// Séparation de domaine : une signature d'une autre appli ou d'un autre usage ne passe pas.
const DOMAIN: &str = "forge update pq1|nitrite\n";

/// Message canonique signé : identique à scripts/sign-update-pq.mjs.
pub fn canonical_message(manifest: &Value) -> Option<String> {
    let version = manifest.get("version")?.as_str()?;
    let mut lines: Vec<String> = Vec::new();
    for (platform, entry) in manifest.get("platforms")?.as_object()? {
        lines.push(format!("{platform}|{}|{}", entry.get("url")?.as_str()?, entry.get("signature")?.as_str()?));
    }
    if lines.is_empty() {
        return None;
    }
    lines.sort();
    Some(format!("{DOMAIN}version:{version}\n{}\n", lines.join("\n")))
}

fn verify_with(public_key_b64: &str, message: &[u8], signature_b64: &str) -> Result<(), String> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let pk_bytes: [u8; ml_dsa_65::PK_LEN] = b64
        .decode(public_key_b64.trim())
        .map_err(|_| "clé publique post-quantique illisible".to_string())?
        .try_into()
        .map_err(|_| "clé publique post-quantique de mauvaise taille".to_string())?;
    let sig: [u8; ml_dsa_65::SIG_LEN] = b64
        .decode(signature_b64.trim())
        .map_err(|_| "signature post-quantique illisible".to_string())?
        .try_into()
        .map_err(|_| "signature post-quantique de mauvaise taille".to_string())?;
    let pk = ml_dsa_65::PublicKey::try_from_bytes(pk_bytes).map_err(|_| "clé publique post-quantique invalide".to_string())?;
    if pk.verify(message, &sig, &[]) { Ok(()) } else { Err("signature post-quantique invalide".to_string()) }
}

/// Vérifie le manifeste de mise à jour (tel que le plugin l'a reçu : `update.rawJson`) avec la clé embarquée.
pub fn verify_manifest(manifest: &Value) -> Result<(), String> {
    verify_manifest_with(PUBLIC_KEY_B64, manifest)
}

fn verify_manifest_with(public_key_b64: &str, manifest: &Value) -> Result<(), String> {
    let sig = manifest.get("pq_signature").and_then(Value::as_str).ok_or("signature post-quantique absente : mise à jour refusée")?;
    let message = canonical_message(manifest).ok_or("manifeste de mise à jour incomplet")?;
    verify_with(public_key_b64, message.as_bytes(), sig)
}

/// Vérifie un fichier isolé (ex. exe portable) : la signature couvre `DOMAIN + nom + SHA-256` (hex minuscule).
pub fn verify_file(name: &str, sha256_hex: &str, signature_b64: &str) -> Result<(), String> {
    let message = format!("{DOMAIN}file:{name}\nsha256:{}\n", sha256_hex.to_ascii_lowercase());
    verify_with(PUBLIC_KEY_B64, message.as_bytes(), signature_b64)
}

/// Commande Tauri : à appeler depuis le front AVANT de proposer ou de télécharger la mise à jour.
#[tauri::command]
pub fn update_verify_pq(raw: Value) -> Result<(), String> {
    verify_manifest(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fips204::traits::Signer;
    use serde_json::json;

    fn signed(manifest: &mut Value) -> String {
        let (pk, sk) = ml_dsa_65::try_keygen().unwrap();
        let msg = canonical_message(manifest).unwrap();
        let sig = sk.try_sign(msg.as_bytes(), &[]).unwrap();
        let b64 = base64::engine::general_purpose::STANDARD;
        manifest["pq_signature"] = json!(b64.encode(sig));
        b64.encode(pk.into_bytes())
    }

    fn sample() -> Value {
        json!({ "version": "1.2.3", "notes": "x", "platforms": {
            "windows-x86_64": { "url": "https://example.test/a.exe", "signature": "SIGA" },
            "linux-x86_64": { "url": "https://example.test/a.AppImage", "signature": "SIGB" } } })
    }

    #[test]
    fn accepts_a_signed_manifest_and_ignores_extra_fields() {
        let mut m = sample();
        let pk = signed(&mut m);
        m["notes"] = json!("changed notes are not covered");
        assert!(verify_manifest_with(&pk, &m).is_ok());
    }

    #[test]
    fn refuses_tampering() {
        let mut m = sample();
        let pk = signed(&mut m);
        for edit in [
            |v: &mut Value| v["version"] = json!("9.9.9"),
            |v: &mut Value| v["platforms"]["windows-x86_64"]["url"] = json!("https://evil.test/a.exe"),
            |v: &mut Value| v["platforms"]["windows-x86_64"]["signature"] = json!("EVIL"),
            |v: &mut Value| { v["platforms"]["mac"] = json!({"url": "u", "signature": "s"}); },
        ] {
            let mut t = m.clone();
            edit(&mut t);
            assert!(verify_manifest_with(&pk, &t).is_err());
        }
    }

    #[test]
    fn refuses_missing_wrong_or_garbage_signature() {
        let mut m = sample();
        let pk = signed(&mut m);
        let mut none = m.clone();
        none.as_object_mut().unwrap().remove("pq_signature");
        assert!(verify_manifest_with(&pk, &none).is_err());
        let mut junk = m.clone();
        junk["pq_signature"] = json!("not base64 !!");
        assert!(verify_manifest_with(&pk, &junk).is_err());
        let mut other = sample();
        let other_pk = signed(&mut other);
        assert!(verify_manifest_with(&other_pk, &m).is_err(), "signature d'une autre clé");
    }

    #[test]
    fn shipped_key_rejects_a_test_signature() {
        let mut m = sample();
        signed(&mut m);
        assert!(verify_manifest(&m).is_err());
    }
}
