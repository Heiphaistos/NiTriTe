/** Tests matériel manuels : liste, clavier de référence, compte rendu. */

export type TestState = "untested" | "ok" | "fault";
export interface TestEntry { id: string; label: string; state: TestState; note: string; detail: string }

export const TESTS: { id: string; label: string }[] = [
  { id: "screen", label: "Écran (pixels morts, couleurs)" },
  { id: "keyboard", label: "Clavier" },
  { id: "mouse", label: "Souris / pavé tactile" },
  { id: "speakers", label: "Haut-parleurs (gauche / droite)" },
  { id: "microphone", label: "Microphone" },
  { id: "webcam", label: "Webcam" },
];

export function freshEntries(): TestEntry[] {
  return TESTS.map((t) => ({ ...t, state: "untested" as TestState, note: "", detail: "" }));
}

export const STATE_LABEL: Record<TestState, string> = { untested: "Non testé", ok: "Bon", fault: "Défaut constaté" };

/** Couleurs du test d'écran : unies pour repérer un pixel mort ou bloqué, puis dégradé. */
export const SCREEN_STEPS: { name: string; css: string }[] = [
  { name: "Noir (pixels allumés en permanence)", css: "#000000" },
  { name: "Blanc (pixels morts, taches)", css: "#ffffff" },
  { name: "Rouge", css: "#ff0000" },
  { name: "Vert", css: "#00ff00" },
  { name: "Bleu", css: "#0000ff" },
  { name: "Gris (uniformité du rétroéclairage)", css: "#808080" },
  { name: "Dégradé (bandes, faux contacts)", css: "linear-gradient(90deg,#000,#fff)" },
];

/** Clavier de référence par position physique (indépendant de la langue). */
export const KEY_ROWS: string[][] = [
  ["Escape", "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "PrintScreen", "Delete"],
  ["Backquote", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8", "Digit9", "Digit0", "Minus", "Equal", "Backspace"],
  ["Tab", "KeyQ", "KeyW", "KeyE", "KeyR", "KeyT", "KeyY", "KeyU", "KeyI", "KeyO", "KeyP", "BracketLeft", "BracketRight", "Enter"],
  ["CapsLock", "KeyA", "KeyS", "KeyD", "KeyF", "KeyG", "KeyH", "KeyJ", "KeyK", "KeyL", "Semicolon", "Quote", "Backslash"],
  ["ShiftLeft", "IntlBackslash", "KeyZ", "KeyX", "KeyC", "KeyV", "KeyB", "KeyN", "KeyM", "Comma", "Period", "Slash", "ShiftRight"],
  ["ControlLeft", "MetaLeft", "AltLeft", "Space", "AltRight", "ContextMenu", "ControlRight", "ArrowLeft", "ArrowUp", "ArrowDown", "ArrowRight"],
];

const SPECIAL: Record<string, string> = {
  Escape: "Échap", PrintScreen: "Impr", Delete: "Suppr", Backspace: "⌫", Tab: "Tab", Enter: "Entrée", CapsLock: "Verr Maj",
  ShiftLeft: "Maj G", ShiftRight: "Maj D", ControlLeft: "Ctrl G", ControlRight: "Ctrl D", MetaLeft: "Win", AltLeft: "Alt", AltRight: "Alt Gr",
  Space: "Espace", ContextMenu: "Menu", ArrowLeft: "←", ArrowUp: "↑", ArrowDown: "↓", ArrowRight: "→",
};

/** Ce que porte chaque position sur un clavier français (AZERTY), affiché tant que la touche n'a pas été pressée. */
const AZERTY: Record<string, string> = {
  Backquote: "²", Digit1: "&", Digit2: "é", Digit3: "\"", Digit4: "'", Digit5: "(", Digit6: "-", Digit7: "è", Digit8: "_", Digit9: "ç", Digit0: "à",
  Minus: ")", Equal: "=", KeyQ: "A", KeyW: "Z", BracketLeft: "^", BracketRight: "$", KeyA: "Q", Semicolon: "M", Quote: "ù", Backslash: "*",
  IntlBackslash: "<", KeyZ: "W", KeyM: ",", Comma: ";", Period: ":", Slash: "!",
};

/** Libellé d'une touche : le caractère réellement produit s'il est connu, sinon celui d'un clavier français à cette position. */
export function keyLabel(code: string, produced?: string): string {
  if (SPECIAL[code]) return SPECIAL[code];
  if (/^F\d+$/.test(code)) return code;
  if (produced && produced.length === 1 && produced.trim()) return produced.toUpperCase();
  if (AZERTY[code]) return AZERTY[code];
  if (code.startsWith("Key")) return code.slice(3);
  return code;
}

export function keyboardSummary(pressed: Set<string>): { tested: number; total: number; missing: string[] } {
  const all = KEY_ROWS.flat();
  const missing = all.filter((c) => !pressed.has(c));
  return { tested: all.length - missing.length, total: all.length, missing };
}

/** Compte rendu : uniquement ce que le technicien a constaté, les tests non faits sont dits non faits. */
export function reportText(entries: TestEntry[], machine: string, when: string): string {
  const lines = ["NiTriTe — Tests matériel (constatés par le technicien)", `Date : ${when}`, ...(machine ? [`Poste : ${machine}`] : []), ""];
  for (const e of entries) {
    lines.push(`${e.label} : ${STATE_LABEL[e.state].toUpperCase()}`);
    if (e.detail) lines.push(`    ${e.detail}`);
    if (e.note.trim()) lines.push(`    Remarque : ${e.note.trim()}`);
  }
  const faults = entries.filter((e) => e.state === "fault").length;
  const untested = entries.filter((e) => e.state === "untested").length;
  lines.push("", faults ? `Bilan : ${faults} défaut(s) constaté(s).` : untested === entries.length ? "Bilan : aucun test effectué." : "Bilan : aucun défaut constaté sur les tests effectués.");
  if (untested && untested < entries.length) lines.push(`${untested} test(s) non effectué(s).`);
  return lines.join("\r\n") + "\r\n";
}
