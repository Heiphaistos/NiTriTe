import { invoke, invokeRaw } from "@/utils/invoke";

/** Demande où enregistrer, écrit le fichier puis l'ouvre. Renvoie le chemin, ou null si annulé. */
export async function saveTextFile(defaultName: string, content: string, ext: string): Promise<string | null> {
  const { save } = await import("@tauri-apps/plugin-dialog");
  const filePath = await save({ defaultPath: defaultName, filters: [{ name: ext.toUpperCase(), extensions: [ext] }] });
  if (!filePath) return null;
  await invoke("save_content_to_path", { path: filePath, content });
  await invokeRaw("open_path", { path: filePath }).catch(() => {});
  return filePath;
}

export function escapeHtml(s: string): string {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}

/** Page HTML autonome et imprimable pour un rapport. */
export function htmlPage(title: string, body: string): string {
  return `<!DOCTYPE html><html lang="fr"><head><meta charset="utf-8"><title>${escapeHtml(title)}</title><style>
body{font-family:Segoe UI,Arial,sans-serif;margin:24px;color:#1b1b1f;font-size:13px}
h1{font-size:20px;margin:0 0 4px}h2{font-size:15px;margin:22px 0 6px;border-bottom:2px solid #e5e5ea;padding-bottom:4px}
.sub{color:#666;margin-bottom:14px}table{border-collapse:collapse;width:100%;margin:6px 0 12px}
th,td{border:1px solid #d9d9e0;padding:4px 8px;text-align:left;vertical-align:top}th{background:#f3f3f7}
.ok{color:#127a3a;font-weight:600}.warn{color:#a15c00;font-weight:600}.bad{color:#b3261e;font-weight:700}.unknown{color:#555;font-weight:600}
tr.warn td{background:#fff6e5}tr.bad td{background:#fdecea}ul{margin:4px 0 8px 18px;padding:0}
.grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(230px,1fr));gap:4px 18px;margin:6px 0}
.grid div span{color:#666}code{font-family:Consolas,monospace;font-size:12px}
@media print{body{margin:8mm}h2{break-after:avoid}table{break-inside:auto}tr{break-inside:avoid}}
</style></head><body>${body}</body></html>`;
}
