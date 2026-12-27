// Gives the program its icon, version details and a manifest.
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icons/house.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let manifest = Path::new(&std::env::var("OUT_DIR").unwrap()).join("setup.manifest");
    let version = format!("{}.0", std::env::var("CARGO_PKG_VERSION").unwrap());
    std::fs::write(&manifest, MANIFEST.replace("1.0.0.0", &version)).unwrap();
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icons/house.ico")
        .set_manifest_file(manifest.to_str().unwrap())
        .set("ProductName", "Home Tools")
        .set("FileDescription", "Home Tools")
        .set("LegalCopyright", "MIT license");
    if let Err(e) = res.compile() {
        println!("cargo:warning=no icon or version details embedded: {e}");
    }
}

/// Runs without administrator rights ("asInvoker" also stops Windows from guessing otherwise because of the word setup), sharp on
/// high-DPI screens, UTF-8 everywhere, long paths.
const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="HomeTools.Setup" version="1.0.0.0"/>
  <dependency><dependentAssembly>
    <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
  </dependentAssembly></dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
    <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
  </requestedPrivileges></security></trustInfo>
  <application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
    <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
    <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
    <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
  </windowsSettings></application>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application>
    <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
  </application></compatibility>
</assembly>
"#;
