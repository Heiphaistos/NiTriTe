import type { BitlockerRecoveryKey, BitlockerVolume } from "@/types/diagnostic";

/**
 * Mise en forme commune des données BitLocker pour l'affichage et tous les
 * exports : toutes les clés de chaque volume avec leur identifiant, et jamais
 * « non chiffré » quand la lecture a échoué.
 */

export const isProtected = (bv: Pick<BitlockerVolume, "protection_status">): boolean =>
  bv.protection_status === "On" || bv.protection_status === "1";

/** Toutes les clés du volume (repli sur l'ancien champ unique). */
export function recoveryKeys(bv: BitlockerVolume): BitlockerRecoveryKey[] {
  if (bv.recovery_keys?.length) return bv.recovery_keys;
  return bv.recovery_password ? [{ id: "", password: bv.recovery_password, valid: true }] : [];
}

export function protectionLabel(bv: BitlockerVolume): string {
  if (isProtected(bv)) return "Protégé";
  if (bv.protection_status === "Off" || bv.protection_status === "0") return "Protection suspendue ou désactivée";
  return "État de protection inconnu";
}

export function encryptionLabel(bv: BitlockerVolume): string {
  const pct = bv.encryption_percent == null ? "pourcentage inconnu" : `${bv.encryption_percent} %`;
  return bv.volume_status ? `${bv.volume_status} (${pct})` : pct;
}

export const NOT_CHECKED = "BitLocker non vérifié par ce scan : lancez le scan complet pour lire les volumes chiffrés et leurs clés";

/**
 * Phrase à afficher quand aucun volume chiffré n'est listé. « Aucun volume
 * chiffré » n'est écrit que si BitLocker a réellement été lu (`checked`).
 */
export function emptyNote(error: string | undefined | null, checked: boolean | undefined = true): string {
  if (error) return `Lecture BitLocker impossible : ${error}`;
  return checked === false ? NOT_CHECKED : "Aucun volume chiffré par BitLocker";
}

/** Lignes texte (exports TXT), une par information. */
export function textLines(volumes: BitlockerVolume[] | undefined | null, error?: string | null, checked: boolean | undefined = true): string[] {
  const out: string[] = [];
  if (error) out.push(`ATTENTION : ${error}`);
  if (!volumes?.length) {
    if (!error) out.push(emptyNote("", checked));
    return out;
  }
  for (const bv of volumes) {
    out.push(`${bv.drive} — ${protectionLabel(bv)} — ${encryptionLabel(bv)}`);
    if (bv.protectors?.length) out.push(`  Protecteurs : ${bv.protectors.join(", ")}`);
    const keys = recoveryKeys(bv);
    if (!keys.length) out.push("  Clé de récupération : AUCUNE sur ce volume");
    keys.forEach((k, i) => {
      out.push(`  Clé de récupération n° ${i + 1}`);
      out.push(`    Identifiant : ${k.id || "inconnu"}`);
      out.push(`    Clé         : ${k.password}`);
      if (!k.valid) out.push("    ATTENTION   : clé non conforme au format BitLocker, à vérifier à la main");
    });
  }
  return out;
}
