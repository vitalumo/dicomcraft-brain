//! Embeds the program icon and Windows version information (shown in Explorer › Properties)
//! when a resource compiler is available. Without one the build still succeeds, just without
//! the embedded icon.

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=installer/app.ico");
    let target = env::var("TARGET").unwrap_or_default();
    if !target.contains("windows") || !target.contains("gnu") {
        return;
    }
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico = manifest.join("installer").join("app.ico");
    if !ico.exists() {
        return;
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(w) = env::var("WINDRES") {
        candidates.push(PathBuf::from(w));
    }
    if let Some(home) = env::var_os("USERPROFILE") {
        candidates.push(PathBuf::from(home).join("devtools").join("w64devkit").join("bin").join("windres.exe"));
    }
    candidates.push(PathBuf::from("windres"));
    let Some(windres) = candidates.into_iter().find(|c| Command::new(c).arg("--version").output().map(|o| o.status.success()).unwrap_or(false)) else {
        println!("cargo:warning=windres not found: the program icon is not embedded");
        return;
    };

    // Work in OUT_DIR (an ASCII path): the resource tools cannot read the project folder's name.
    if std::fs::copy(&ico, out.join("app.ico")).is_err() {
        return;
    }
    let v = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "1.0.0".into());
    let mut n: Vec<u32> = v.split('.').filter_map(|x| x.parse().ok()).collect();
    n.resize(4, 0);
    let rc = format!(
        r#"1 ICON "app.ico"
1 VERSIONINFO
FILEVERSION {a},{b},{c},{d}
PRODUCTVERSION {a},{b},{c},{d}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "FileDescription", "DICOM Viewer"
      VALUE "ProductName", "DICOM Viewer"
      VALUE "FileVersion", "{v}"
      VALUE "ProductVersion", "{v}"
      VALUE "OriginalFilename", "dicom-viewer.exe"
      VALUE "Comments", "Not a certified medical device. Analysis module for research use."
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        a = n[0],
        b = n[1],
        c = n[2],
        d = n[3],
    );
    if std::fs::write(out.join("app.rc"), rc).is_err() {
        return;
    }
    let mut cmd = Command::new(&windres);
    cmd.current_dir(&out).args(["-i", "app.rc", "-O", "coff", "-o", "app_res.o"]);
    // windres runs the C preprocessor that sits next to it
    if let Some(dir) = windres.parent().filter(|d| !d.as_os_str().is_empty()) {
        let path = env::var_os("PATH").unwrap_or_default();
        let mut paths = vec![dir.to_path_buf()];
        paths.extend(env::split_paths(&path));
        if let Ok(p) = env::join_paths(paths) {
            cmd.env("PATH", p);
        }
    }
    match cmd.output() {
        Ok(o) if o.status.success() => {
            println!("cargo:rustc-link-arg-bins={}", out.join("app_res.o").display());
        }
        Ok(o) => println!("cargo:warning=icon not embedded: {}", String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("")),
        Err(e) => println!("cargo:warning=icon not embedded: {e}"),
    }
}
