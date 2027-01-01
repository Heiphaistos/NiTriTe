//! Conversion image / exécutable vers .ico multi-tailles. GDI+ (System.Drawing via PowerShell) redimensionne
//! en PNG ; le conteneur ICO (PNG intégrés, accepté depuis Vista) est assemblé ici.
use super::util::{err, run};
use crate::error::NiTriTeError;
use crate::utils::ps::PsEsc;
use std::path::Path;

pub const SIZES: [u32; 6] = [16, 32, 48, 64, 128, 256];

/// Assemble un fichier ICO à partir de frames PNG carrées (taille, octets PNG).
pub fn build_ico(frames: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let n = frames.len() as u16;
    let mut out = vec![0, 0, 1, 0];
    out.extend(n.to_le_bytes());
    let mut offset = 6 + 16 * frames.len() as u32;
    for (size, png) in frames {
        let dim = if *size >= 256 { 0 } else { *size as u8 }; // 0 = 256
        out.extend([dim, dim, 0, 0, 1, 0, 32, 0]);
        out.extend((png.len() as u32).to_le_bytes());
        out.extend(offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for (_, png) in frames { out.extend(png); }
    out
}

fn ps_quote(p: &str) -> String { format!("'{}'", p.ps_esc()) }

fn check_paths(src: &str, dst: &str) -> Result<(), NiTriTeError> {
    if !Path::new(src).is_file() { return Err(err("fichier source introuvable")); }
    if !dst.to_lowercase().ends_with(".ico") { return Err(err("la sortie doit finir par .ico")); }
    if !Path::new(dst).is_absolute() { return Err(err("chemin de sortie absolu requis")); }
    Ok(())
}

/// `src` : image (png/jpg/bmp/gif/tiff) ou exécutable/dll (icône associée, une seule taille source).
pub fn convert(src: &str, dst: &str, sizes: &[u32]) -> Result<usize, NiTriTeError> {
    check_paths(src, dst)?;
    let sizes: Vec<u32> = sizes.iter().copied().filter(|s| SIZES.contains(s)).collect();
    if sizes.is_empty() { return Err(err("aucune taille valide")); }
    let tmp = std::env::temp_dir().join(format!("nitrite-ico-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).map_err(|e| err(e.to_string()))?;
    let list = sizes.iter().map(|s| s.to_string()).collect::<Vec<_>>().join(",");
    let script = format!(
        "Add-Type -AssemblyName System.Drawing; $src={s}; $t={t};\
         $ext=[IO.Path]::GetExtension($src).ToLower();\
         if(@('.exe','.dll','.ico').Contains($ext)){{ $i=[System.Drawing.Icon]::ExtractAssociatedIcon($src); $img=$i.ToBitmap() }} else {{ $img=[System.Drawing.Image]::FromFile($src) }};\
         foreach($n in @({list})){{ $b=New-Object System.Drawing.Bitmap $n,$n; $g=[System.Drawing.Graphics]::FromImage($b);\
         $g.InterpolationMode='HighQualityBicubic'; $g.SmoothingMode='HighQuality'; $g.PixelOffsetMode='HighQuality'; $g.Clear([System.Drawing.Color]::Transparent);\
         $g.DrawImage($img,0,0,$n,$n); $g.Dispose(); $b.Save((Join-Path $t \"$n.png\"),[System.Drawing.Imaging.ImageFormat]::Png); $b.Dispose() }}; $img.Dispose()",
        s = ps_quote(src), t = ps_quote(&tmp.to_string_lossy()));
    let (code, out) = run("powershell", &["-NoProfile", "-NonInteractive", "-Command", &script])?;
    let result = (|| {
        if code != 0 { return Err(err(format!("conversion échouée : {}", out.trim()))); }
        let mut frames = vec![];
        for s in &sizes { frames.push((*s, std::fs::read(tmp.join(format!("{s}.png"))).map_err(|e| err(e.to_string()))?)); }
        std::fs::write(dst, build_ico(&frames)).map_err(|e| err(e.to_string()))?;
        Ok(frames.len())
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

#[tauri::command]
pub async fn image_to_ico(src: String, dst: String, sizes: Vec<u32>) -> Result<usize, NiTriTeError> {
    tokio::task::spawn_blocking(move || convert(&src, &dst, &sizes)).await.map_err(|e| err(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typographic_quote_cannot_leave_the_string() {
        assert_eq!(ps_quote("é’; calc ;‘.png"), "'é’’; calc ;‘‘.png'");
    }

    #[test]
    fn ico_header_and_offsets() {
        let ico = build_ico(&[(16, vec![1, 2, 3]), (256, vec![9; 5])]);
        assert_eq!(&ico[..6], &[0, 0, 1, 0, 2, 0]);
        assert_eq!(ico[6], 16); assert_eq!(ico[22], 0); // 256 => 0
        assert_eq!(u32::from_le_bytes(ico[14..18].try_into().unwrap()), 3); // taille frame 1
        assert_eq!(u32::from_le_bytes(ico[18..22].try_into().unwrap()), 38); // offset frame 1 = 6 + 2*16
        assert_eq!(u32::from_le_bytes(ico[34..38].try_into().unwrap()), 41); // offset frame 2
        assert_eq!(ico.len(), 6 + 32 + 3 + 5);
    }

    #[test]
    fn rejects_bad_paths() {
        assert!(convert("Z:\\absent.png", "C:\\x.ico", &[16]).is_err());
        assert!(convert("C:\\Windows\\System32\\notepad.exe", "C:\\x.txt", &[16]).is_err());
    }

    #[test]
    fn converts_real_exe_icon_to_valid_ico() {
        let out = std::env::temp_dir().join(format!("ntr-{}.ico", std::process::id()));
        let n = convert(r"C:\Windows\System32\notepad.exe", &out.to_string_lossy(), &[16, 32, 256]).unwrap();
        let b = std::fs::read(&out).unwrap();
        let _ = std::fs::remove_file(&out);
        assert_eq!(n, 3);
        assert_eq!(&b[..6], &[0, 0, 1, 0, 3, 0]);
        assert_eq!(&b[54..58], &[0x89, b'P', b'N', b'G']);
    }
}
