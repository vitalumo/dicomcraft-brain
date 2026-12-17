//! Embeds the program icon and Windows version information (shown in Explorer › Properties)
//! when a resource compiler is available. Without one the build still succeeds, just without
//! the embedded icon.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=installer/app.ico");
    let target = env::var("TARGET").unwrap_or_default();
    if !target.contains("windows") {
        return;
    }
    let msvc = target.contains("msvc");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico = manifest.join("installer").join("app.ico");
    if !ico.exists() {
        return;
    }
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
      VALUE "FileDescription", "Dicomcraft-neurospine"
      VALUE "ProductName", "Dicomcraft-neurospine"
      VALUE "FileVersion", "{v}"
      VALUE "ProductVersion", "{v}"
      VALUE "OriginalFilename", "dicom-viewer.exe"
      VALUE "CompanyName", "Seon-Jin Yoon"
      VALUE "LegalCopyright", "Copyright (C) 2026 Seon-Jin Yoon. All rights reserved."
      VALUE "LegalTrademarks", "Source-available. Copyright reserved; no modification or redistribution without consent."
      VALUE "Comments", "(C) Seon-Jin Yoon. Freeware, source-available (not open source); modification/redistribution restricted. Not a certified medical device; analysis module for research use."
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
    if msvc {
        embed_msvc(&out);
    } else {
        embed_gnu(&out);
    }
}

/// MSVC toolchain: the Windows SDK resource compiler (rc.exe) makes app.res, which link.exe takes.
fn embed_msvc(out: &Path) {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(r) = env::var("RC") {
        candidates.push(PathBuf::from(r));
    }
    for root in [r"C:\Program Files (x86)\Windows Kits\10\bin", r"C:\Program Files\Windows Kits\10\bin"] {
        if let Ok(rd) = std::fs::read_dir(root) {
            let mut vers: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.join("x64").join("rc.exe").exists()).collect();
            vers.sort();
            candidates.extend(vers.into_iter().rev().map(|p| p.join("x64").join("rc.exe")));
        }
    }
    candidates.push(PathBuf::from("rc.exe"));
    let Some(rc) = candidates.into_iter().find(|c| Command::new(c).arg("/?").output().is_ok()) else {
        println!("cargo:warning=rc.exe not found: the program icon and version are not embedded");
        return;
    };
    match Command::new(&rc).current_dir(out).args(["/nologo", "/fo", "app.res", "app.rc"]).output() {
        Ok(o) if o.status.success() => {
            println!("cargo:rustc-link-arg-bins={}", out.join("app.res").display());
        }
        Ok(o) => println!("cargo:warning=icon not embedded: {}", String::from_utf8_lossy(&o.stdout).lines().last().unwrap_or("")),
        Err(e) => println!("cargo:warning=icon not embedded: {e}"),
    }
}

/// GNU toolchain: windres makes a COFF object that is linked in.
fn embed_gnu(out: &Path) {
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
    let mut cmd = Command::new(&windres);
    cmd.current_dir(out).args(["-i", "app.rc", "-O", "coff", "-o", "app_res.o"]);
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
