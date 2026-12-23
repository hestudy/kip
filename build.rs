use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR missing"));
    let ico_path = out_dir.join("kip.ico");
    let rc_path = out_dir.join("kip.rc");
    let res_path = out_dir.join("kip.res");

    let ico_bytes = generate_kip_ico();
    if fs::write(&ico_path, ico_bytes).is_err() {
        return;
    }

    let pkg_ver = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".into());
    let nums: Vec<u16> = pkg_ver
        .split(['.', '-'])
        .take(3)
        .filter_map(|s| s.parse::<u16>().ok())
        .collect();
    let maj = nums.first().copied().unwrap_or(0);
    let min = nums.get(1).copied().unwrap_or(1);
    let pat = nums.get(2).copied().unwrap_or(0);

    let rc_content = format!(
        r#"1 ICON "kip.ico"

1 VERSIONINFO
FILEVERSION {maj},{min},{pat},0
PRODUCTVERSION {maj},{min},{pat},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "Kip"
      VALUE "FileDescription", "Kip - Native GPU OCR & Multi-Engine Translator"
      VALUE "FileVersion", "{pkg_ver}"
      VALUE "InternalName", "kip.exe"
      VALUE "OriginalFilename", "kip.exe"
      VALUE "ProductName", "Kip"
      VALUE "ProductVersion", "{pkg_ver}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 1200
  END
END
"#
    );

    if fs::write(&rc_path, rc_content).is_err() {
        return;
    }

    if let Some(rc_bin) = find_rc_compiler() {
        let ok = Command::new(rc_bin)
            .current_dir(&out_dir)
            .args(["/nologo", "/fo"])
            .arg(&res_path)
            .arg(&rc_path)
            .status()
            .is_ok_and(|s| s.success());
        if ok && res_path.exists() {
            println!("cargo:rustc-link-arg-bin=kip={}", res_path.display());
        }
    }
}

fn find_rc_compiler() -> Option<PathBuf> {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }

    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| "x86_64".into());
    let arch_dir = match target_arch.as_str() {
        "aarch64" => "arm64",
        "x86" => "x86",
        _ => "x64",
    };

    let kits_root = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let entries = fs::read_dir(kits_root).ok()?;
    let mut versions: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    versions.reverse();

    for ver_dir in versions {
        let candidate = ver_dir.join(arch_dir).join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Synthesize a crisp multi-resolution (16px, 32px, 48px) ICO containing
/// Kip's signature Indigo (#4f46e5) rounded squircle and bold white 'K'.
fn generate_kip_ico() -> Vec<u8> {
    let sizes: [u32; 3] = [16, 32, 48];
    let images: Vec<(u32, Vec<u8>)> = sizes
        .iter()
        .map(|&s| (s, render_dib_icon_entry(s)))
        .collect();

    let count = images.len() as u16;
    let mut out = Vec::new();
    // ICONDIR header
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // type = ICO
    out.extend_from_slice(&count.to_le_bytes());

    let mut offset = 6u32 + (images.len() as u32) * 16;
    for (size, data) in &images {
        let dim = if *size >= 256 { 0u8 } else { *size as u8 };
        out.push(dim); // width
        out.push(dim); // height
        out.push(0); // palette colors
        out.push(0); // reserved
        out.extend_from_slice(&1u16.to_le_bytes()); // planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bpp
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }

    for (_, data) in images {
        out.extend_from_slice(&data);
    }
    out
}

fn render_dib_icon_entry(size: u32) -> Vec<u8> {
    let s = size as f32;
    let half = s * 0.468_75;
    let radius = s * 0.22;
    let cx = (s - 1.0) * 0.5;
    let cy = (s - 1.0) * 0.5;

    let mut dib = Vec::new();
    // BITMAPINFOHEADER (40 bytes) — height is 2*size (XOR + AND masks)
    dib.extend_from_slice(&40u32.to_le_bytes());
    dib.extend_from_slice(&(size as i32).to_le_bytes());
    dib.extend_from_slice(&((size * 2) as i32).to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes()); // planes
    dib.extend_from_slice(&32u16.to_le_bytes()); // bitcount
    dib.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    dib.extend_from_slice(&0u32.to_le_bytes()); // size image
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());

    // Bottom-up BGRA pixel rows
    for y_inv in 0..size {
        let y = size - 1 - y_inv;
        for x in 0..size {
            let mut bg_cov = 0.0_f32;
            let mut fg_cov = 0.0_f32;
            for sy in 0..4 {
                for sx in 0..4 {
                    let px = x as f32 + (sx as f32 + 0.5) * 0.25;
                    let py = y as f32 + (sy as f32 + 0.5) * 0.25;

                    let dx = (px - cx).abs() - (half - radius);
                    let dy = (py - cy).abs() - (half - radius);
                    let dist = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius;
                    if dist <= 0.0 {
                        bg_cov += 1.0;
                    }

                    // Normalized coordinates [0, 32] matching tray icon 'K'
                    let nx = px * (32.0 / s);
                    let ny = py * (32.0 / s);

                    let in_stem = (9.2..=13.0).contains(&nx) && (7.2..=24.8).contains(&ny);
                    let upper_dist = dist_point_to_segment(nx, ny, 12.2, 16.3, 21.8, 8.2);
                    let lower_dist = dist_point_to_segment(nx, ny, 14.3, 14.6, 22.4, 24.4);
                    if in_stem || upper_dist <= 2.15 || lower_dist <= 2.15 {
                        fg_cov += 1.0;
                    }
                }
            }
            bg_cov /= 16.0;
            fg_cov = (fg_cov / 16.0).min(bg_cov);

            // Slight vertical indigo gradient (#6366f1 -> #4338ca)
            let t = (y as f32) / s;
            let bg_r = 99.0 * (1.0 - t) + 67.0 * t;
            let bg_g = 102.0 * (1.0 - t) + 56.0 * t;
            let bg_b = 241.0 * (1.0 - t) + 202.0 * t;

            let alpha = (bg_cov * 255.0).round().clamp(0.0, 255.0) as u8;
            let mix = if bg_cov > 0.0 { fg_cov / bg_cov } else { 0.0 };
            let r = (bg_r * (1.0 - mix) + 255.0 * mix).round().clamp(0.0, 255.0) as u8;
            let g = (bg_g * (1.0 - mix) + 255.0 * mix).round().clamp(0.0, 255.0) as u8;
            let b = (bg_b * (1.0 - mix) + 255.0 * mix).round().clamp(0.0, 255.0) as u8;

            dib.push(b);
            dib.push(g);
            dib.push(r);
            dib.push(alpha);
        }
    }

    // 1-bit AND mask (row stride padded to 4 bytes)
    let mask_row_bytes = (size.div_ceil(32) * 4) as usize;
    dib.resize(dib.len() + mask_row_bytes * (size as usize), 0u8);
    dib
}

fn dist_point_to_segment(px: f32, py: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len_sq = dx * dx + dy * dy;
    let t = if len_sq <= 1e-6 {
        0.0
    } else {
        (((px - x1) * dx + (py - y1) * dy) / len_sq).clamp(0.0, 1.0)
    };
    let proj_x = x1 + t * dx;
    let proj_y = y1 + t * dy;
    (px - proj_x).hypot(py - proj_y)
}
