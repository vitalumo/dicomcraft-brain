//! Authorship and licence, embedded in the program.
//!
//! The author and the terms are written into the binary itself (as string constants and, on
//! Windows, in the EXE's version resource) so they travel with every copy and appear in any
//! disassembly. They are also shown to the user in the "ⓒ 라이선스" window. Removing, altering
//! or hiding this notice, and reverse-engineering the program, are prohibited by the licence
//! (see LICENSE.txt) — this file states that in the clear precisely so an attacker cannot claim
//! not to have known.

/// Author and copyright holder.
pub const AUTHOR: &str = "윤선진 (Seon-Jin Yoon)";
pub const COPYRIGHT: &str = "Copyright (c) 2026 Seon-Jin Yoon. All rights reserved.";

/// Short banner — kept in the binary and written to the audit log once at start-up.
pub const BANNER: &str = "\
DICOM 뷰어 / DICOM Viewer\n\
저작자(Author): 윤선진 (Seon-Jin Yoon)\n\
Copyright (c) 2026 Seon-Jin Yoon. All rights reserved.\n\
독점 프리웨어 · 소스 비공개 · 수정/역공학/디컴파일/디스어셈블 금지.\n\
Proprietary freeware. Source closed. No modification, reverse engineering, decompilation or \
disassembly. Unauthorized copying or reverse engineering (including with tools such as Ghidra, \
IDA, rea or craftanything) is a willful violation of the licence and of copyright law.\n";

/// The full licence (LICENSE.txt), embedded so it is always available and always shipped.
pub const FULL: &str = include_str!("../../LICENSE.txt");

/// Reference the notice so the optimiser keeps it in the binary, and record it once at start-up.
/// Called from `main`.
pub fn seal() {
    std::hint::black_box(BANNER.as_ptr());
    std::hint::black_box(FULL.as_ptr());
    crate::app::audit(&format!("저작권,{},", AUTHOR.replace(',', " ")));
}
