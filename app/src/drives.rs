//! CD·DVD and USB drives, and the folder where discs are copied while they are read
//! (`%LOCALAPPDATA%\DicomViewer\discs\<label>_<serial>`), so a disc can be taken out — or the
//! next disc put into the same drive — and its studies still be shown.
//!
//! On Windows the drive type, volume label and serial number come straight from kernel32
//! (no extra crate). Elsewhere every path counts as an ordinary folder.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DriveKind {
    Optical,
    Removable,
    Fixed,
    Network,
    Unknown,
}

#[derive(Clone, Debug)]
pub struct Drive {
    /// "E:\"
    pub root: PathBuf,
    pub kind: DriveKind,
    pub label: String,
    pub serial: u32,
    /// a DICOMDIR at the top of the disc
    pub dicomdir: bool,
}

impl Drive {
    /// "E:" + label, e.g. "E: SNUH_20231204"
    pub fn name(&self) -> String {
        let letter = self.root.to_string_lossy().trim_end_matches('\\').to_string();
        if self.label.is_empty() {
            letter
        } else {
            format!("{letter} {}", self.label)
        }
    }
}

#[cfg(windows)]
#[allow(non_snake_case)]
mod sys {
    #[link(name = "kernel32")]
    extern "system" {
        pub fn GetLogicalDrives() -> u32;
        pub fn GetDriveTypeW(root: *const u16) -> u32;
        pub fn GetVolumeInformationW(
            root: *const u16,
            name: *mut u16,
            name_len: u32,
            serial: *mut u32,
            max_component: *mut u32,
            flags: *mut u32,
            fs_name: *mut u16,
            fs_name_len: u32,
        ) -> i32;
        pub fn SetThreadErrorMode(new_mode: u32, old_mode: *mut u32) -> i32;
        pub fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
        pub fn GlobalMemoryStatusEx(status: *mut MemoryStatusEx) -> i32;
        pub fn GetCurrentThread() -> isize;
        pub fn SetThreadPriority(thread: isize, priority: i32) -> i32;
    }

    #[repr(C)]
    #[derive(Default)]
    pub struct MemoryStatusEx {
        pub length: u32,
        pub memory_load: u32,
        pub total_phys: u64,
        pub avail_phys: u64,
        pub total_page_file: u64,
        pub avail_page_file: u64,
        pub total_virtual: u64,
        pub avail_virtual: u64,
        pub avail_extended_virtual: u64,
    }
}

/// The PC's memory: (total, free now), bytes.
pub fn memory() -> Option<(u64, u64)> {
    #[cfg(windows)]
    {
        let mut st = sys::MemoryStatusEx { length: std::mem::size_of::<sys::MemoryStatusEx>() as u32, ..Default::default() };
        let ok = unsafe { sys::GlobalMemoryStatusEx(&mut st) };
        (ok != 0 && st.total_phys > 0).then_some((st.total_phys, st.avail_phys))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Background reading below normal priority, so the window answers at once even on a slow PC.
pub fn lower_thread_priority() {
    #[cfg(windows)]
    unsafe {
        // THREAD_PRIORITY_BELOW_NORMAL
        sys::SetThreadPriority(sys::GetCurrentThread(), -1);
    }
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// "E:\" for a path on drive E (None for UNC and relative paths).
pub fn drive_root(path: &Path) -> Option<String> {
    let s = path.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    let b = s.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':').then(|| format!("{}:\\", (b[0] as char).to_ascii_uppercase()))
}

/// What kind of drive a path is on.
pub fn kind_of(path: &Path) -> DriveKind {
    let s = path.to_string_lossy();
    if s.starts_with(r"\\") && !s.starts_with(r"\\?\") {
        return DriveKind::Network;
    }
    let Some(root) = drive_root(path) else { return DriveKind::Unknown };
    #[cfg(windows)]
    {
        match unsafe { sys::GetDriveTypeW(wide(&root).as_ptr()) } {
            2 => DriveKind::Removable,
            3 => DriveKind::Fixed,
            4 => DriveKind::Network,
            5 => DriveKind::Optical,
            _ => DriveKind::Unknown,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = root;
        DriveKind::Unknown
    }
}

/// Label and serial number of the volume in a drive; None when the drive is empty. Never shows
/// Windows' "insert a disk" box. Can take a moment while a disc spins up.
pub fn volume(root: &str) -> Option<(String, u32)> {
    #[cfg(windows)]
    {
        let w = wide(root);
        let mut name = [0u16; 261];
        let mut serial = 0u32;
        let mut old = 0u32;
        // SEM_FAILCRITICALERRORS | SEM_NOOPENFILEERRORBOX
        unsafe { sys::SetThreadErrorMode(0x0001 | 0x8000, &mut old) };
        let ok = unsafe {
            sys::GetVolumeInformationW(w.as_ptr(), name.as_mut_ptr(), name.len() as u32, &mut serial, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), 0)
        };
        unsafe { sys::SetThreadErrorMode(old, std::ptr::null_mut()) };
        if ok == 0 {
            return None;
        }
        let n = name.iter().position(|c| *c == 0).unwrap_or(name.len());
        Some((String::from_utf16_lossy(&name[..n]).trim().to_string(), serial))
    }
    #[cfg(not(windows))]
    {
        let _ = root;
        None
    }
}

/// CD·DVD drives and USB drives that have something in them. Slow while a disc spins up: call
/// it from a worker thread.
pub fn removable_drives() -> Vec<Drive> {
    let mut out = Vec::new();
    #[cfg(windows)]
    {
        let mask = unsafe { sys::GetLogicalDrives() };
        for i in 0..26u32 {
            if mask & (1 << i) == 0 {
                continue;
            }
            let root = format!("{}:\\", (b'A' + i as u8) as char);
            let kind = kind_of(Path::new(&root));
            if !matches!(kind, DriveKind::Optical | DriveKind::Removable) {
                continue;
            }
            let Some((label, serial)) = volume(&root) else { continue };
            let dicomdir = Path::new(&root).join("DICOMDIR").exists();
            out.push(Drive { root: PathBuf::from(&root), kind, label, serial, dicomdir });
        }
    }
    out
}

/// Free space on the drive of `path`, bytes.
pub fn free_bytes(path: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        let mut p = path.to_path_buf();
        while !p.exists() {
            p = p.parent()?.to_path_buf();
        }
        let w = wide(&p.to_string_lossy());
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        let ok = unsafe { sys::GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, &mut total, &mut free) };
        (ok != 0).then_some(avail)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

// ---------------------------------------------------------------------------------------------
// Copies of discs
// ---------------------------------------------------------------------------------------------

/// `%LOCALAPPDATA%\DicomViewer\discs`
pub fn store_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("DicomViewer").join("discs")
}

/// Folder name for the copy of a disc: its label (made safe for a file name) and serial
/// number, so the same disc put in again reuses its copy.
pub fn store_name(label: &str, serial: u32) -> String {
    let safe: String = label
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(40)
        .collect();
    let safe = safe.trim_matches('_');
    format!("{}_{serial:08X}", if safe.is_empty() { "DISC" } else { safe })
}

const INFO_FILE: &str = "disc-info.txt";

/// Remember what a copy is (label and when it was made).
pub fn write_store_info(dir: &Path, label: &str) {
    let _ = std::fs::create_dir_all(dir);
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let _ = std::fs::write(dir.join(INFO_FILE), format!("label={label}\ncopied={secs}\n"));
}

#[derive(Clone, Debug)]
pub struct Stored {
    pub dir: PathBuf,
    pub label: String,
    /// "2026-12-17"
    pub date: String,
    pub bytes: u64,
    pub files: usize,
}

/// Discs copied earlier, newest first (walks the copies to count their size).
pub fn stored_discs() -> Vec<Stored> {
    let Ok(rd) = std::fs::read_dir(store_dir()) else { return vec![] };
    let mut out: Vec<(u64, Stored)> = Vec::new();
    for e in rd.flatten() {
        let dir = e.path();
        if !dir.is_dir() {
            continue;
        }
        let info = std::fs::read_to_string(dir.join(INFO_FILE)).unwrap_or_default();
        let field = |k: &str| info.lines().find_map(|l| l.strip_prefix(k)).unwrap_or("").trim().to_string();
        let secs: u64 = field("copied=").parse().unwrap_or(0);
        let label = field("label=");
        let (mut bytes, mut files) = (0u64, 0usize);
        let mut stack = vec![dir.clone()];
        while let Some(d) = stack.pop() {
            for f in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = f.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.file_name().is_some_and(|n| n != INFO_FILE) {
                    bytes += f.metadata().map(|m| m.len()).unwrap_or(0);
                    files += 1;
                }
            }
        }
        let name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        out.push((secs, Stored { dir, label: if label.is_empty() { name } else { label }, date: civil_date(secs), bytes, files }));
    }
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out.into_iter().map(|x| x.1).collect()
}

/// Delete a copy (files copied from a disc may be read-only).
pub fn remove_stored(dir: &Path) -> std::io::Result<()> {
    if !dir.starts_with(store_dir()) {
        return Err(std::io::Error::other("복사본 폴더가 아닙니다"));
    }
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for f in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = f.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(m) = f.metadata() {
                let mut perm = m.permissions();
                if perm.readonly() {
                    #[allow(clippy::permissions_set_readonly_false)]
                    perm.set_readonly(false);
                    let _ = std::fs::set_permissions(&p, perm);
                }
            }
        }
    }
    std::fs::remove_dir_all(dir)
}

/// Copy one file of a disc into its copy folder (skipped when an equal-sized copy is there).
/// Returns the bytes copied. Written under a temporary name first, so a half-copied file is
/// never taken for a whole one.
pub fn copy_file(from: &Path, to: &Path) -> std::io::Result<u64> {
    let len = std::fs::metadata(from)?.len();
    if let Ok(m) = std::fs::metadata(to) {
        if m.len() == len {
            return Ok(0);
        }
        let mut perm = m.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        let _ = std::fs::set_permissions(to, perm);
        let _ = std::fs::remove_file(to);
    }
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut tmp = to.as_os_str().to_owned();
    tmp.push(".part");
    let tmp = PathBuf::from(tmp);
    std::fs::copy(from, &tmp)?;
    if let Ok(m) = std::fs::metadata(&tmp) {
        let mut perm = m.permissions();
        if perm.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            let _ = std::fs::set_permissions(&tmp, perm);
        }
    }
    std::fs::rename(&tmp, to)?;
    Ok(len)
}

/// "2026-12-17" from seconds since 1970 (UTC).
fn civil_date(secs: u64) -> String {
    if secs == 0 {
        return String::new();
    }
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// "1.2 GB", "340 MB"
pub fn size_text(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{mb:.0} MB")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_roots_dates() {
        assert_eq!(drive_root(Path::new(r"e:\DICOM\IM1")).as_deref(), Some(r"E:\"));
        assert_eq!(drive_root(Path::new(r"\\?\D:\x")).as_deref(), Some(r"D:\"));
        assert_eq!(drive_root(Path::new(r"\\server\share")), None);
        assert_eq!(kind_of(Path::new(r"\\server\share\a")), DriveKind::Network);
        assert_eq!(store_name("SNUH 2023/12", 0xAB), "SNUH_2023_12_000000AB");
        assert_eq!(store_name("", 1), "DISC_00000001");
        assert_eq!(civil_date(0), "");
        assert_eq!(civil_date(1_797_465_600), "2026-12-17");
        assert_eq!(size_text(3 * 1024 * 1024 * 1024 / 2), "1.5 GB");
    }

    #[test]
    fn copy_skips_equal_files() {
        let dir = std::env::temp_dir().join(format!("dv-drives-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let (a, b) = (dir.join("a.dcm"), dir.join("sub").join("a.dcm"));
        std::fs::write(&a, b"0123456789").unwrap();
        assert_eq!(copy_file(&a, &b).unwrap(), 10);
        assert_eq!(copy_file(&a, &b).unwrap(), 0);
        assert_eq!(std::fs::read(&b).unwrap(), b"0123456789");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
