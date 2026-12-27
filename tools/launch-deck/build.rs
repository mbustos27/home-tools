// Gives the program its icon (drawn here, no image files), version details and a manifest.
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = std::env::var("OUT_DIR").unwrap();
    let ico = Path::new(&out).join("launch-deck.ico");
    std::fs::write(&ico, icon::ico(&[16, 20, 24, 32, 48, 64, 256])).unwrap();
    let manifest = Path::new(&out).join("launch-deck.manifest");
    let version = format!("{}.0", std::env::var("CARGO_PKG_VERSION").unwrap());
    std::fs::write(&manifest, MANIFEST.replace("1.0.0.0", &version)).unwrap();
    let mut res = winresource::WindowsResource::new();
    res.set_icon(ico.to_str().unwrap())
        .set_manifest_file(manifest.to_str().unwrap())
        .set("ProductName", "launch-deck")
        .set("FileDescription", "launch-deck")
        .set("LegalCopyright", "MIT license")
        .set("OriginalFilename", "launch-deck.exe");
    if let Err(e) = res.compile() {
        println!("cargo:warning=no icon or version details embedded: {e}");
    }
}

/// Sharp on high-DPI screens, modern common controls, UTF-8 everywhere, Windows 10 and 11.
const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="LaunchDeck" version="1.0.0.0"/>
  <dependency><dependentAssembly>
    <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
  </dependentAssembly></dependency>
  <application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
    <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
    <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
  </windowsSettings></application>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application>
    <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
  </application></compatibility>
</assembly>
"#;

/// The icon: a rose tile with two cards behind a play mark.
mod icon {
    type Rgba = [f32; 4];

    fn tile(x: f32, y: f32, cx: f32, cy: f32, half: (f32, f32), r: f32) -> bool {
        let (dx, dy) = ((x - cx).abs() - half.0 + r, (y - cy).abs() - half.1 + r);
        dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) <= r
    }

    /// The color at a point of the 64x64 design.
    fn sample(x: f32, y: f32) -> Rgba {
        if !tile(x, y, 32.0, 32.0, (31.0, 31.0), 14.0) {
            return [0.0; 4];
        }
        let play = x >= 27.0 && (y - 38.0).abs() <= (41.0 - x) * 0.62;
        if play {
            return [0.737, 0.118, 0.278, 1.0];
        }
        if tile(x, y, 32.0, 38.0, (20.0, 14.0), 5.0) {
            return [1.0, 1.0, 1.0, 1.0];
        }
        if tile(x, y, 32.0, 22.0, (15.0, 9.0), 4.0) {
            return [0.969, 0.72, 0.77, 1.0];
        }
        [0.737, 0.118, 0.278, 1.0]
    }

    /// One size as bottom-up BGRA rows, each pixel averaged over a 4x4 grid of samples.
    fn pixels(n: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity((n * n * 4) as usize);
        for row in (0..n).rev() {
            for col in 0..n {
                let mut acc = [0.0f32; 4];
                for sy in 0..4 {
                    for sx in 0..4 {
                        let s = sample(
                            (col as f32 + (sx as f32 + 0.5) / 4.0) * 64.0 / n as f32,
                            (row as f32 + (sy as f32 + 0.5) / 4.0) * 64.0 / n as f32,
                        );
                        for k in 0..3 {
                            acc[k] += s[k] * s[3];
                        }
                        acc[3] += s[3];
                    }
                }
                let a = acc[3] / 16.0;
                let col_of = |k: usize| if acc[3] > 0.0 { (acc[k] / acc[3] * 255.0).round() as u8 } else { 0 };
                out.extend_from_slice(&[col_of(2), col_of(1), col_of(0), (a * 255.0).round() as u8]);
            }
        }
        out
    }

    /// A Windows icon file holding each size as a 32-bit image with alpha.
    pub fn ico(sizes: &[u32]) -> Vec<u8> {
        let images: Vec<Vec<u8>> = sizes
            .iter()
            .map(|&n| {
                let mask_row = n.div_ceil(32) * 4;
                let mut b = vec![];
                for v in [40u32, n, n * 2] {
                    b.extend_from_slice(&v.to_le_bytes());
                }
                b.extend_from_slice(&1u16.to_le_bytes());
                b.extend_from_slice(&32u16.to_le_bytes());
                for v in [0u32, n * n * 4 + mask_row * n, 0, 0, 0, 0] {
                    b.extend_from_slice(&v.to_le_bytes());
                }
                b.extend(pixels(n));
                b.extend(std::iter::repeat_n(0u8, (mask_row * n) as usize));
                b
            })
            .collect();
        let mut out = vec![0, 0, 1, 0];
        out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
        let mut offset = 6 + 16 * sizes.len() as u32;
        for (n, img) in sizes.iter().zip(&images) {
            let dim = if *n >= 256 { 0 } else { *n as u8 };
            out.extend_from_slice(&[dim, dim, 0, 0]);
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&32u16.to_le_bytes());
            out.extend_from_slice(&(img.len() as u32).to_le_bytes());
            out.extend_from_slice(&offset.to_le_bytes());
            offset += img.len() as u32;
        }
        for img in images {
            out.extend(img);
        }
        out
    }
}
