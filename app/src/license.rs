//! Authorship and licence, embedded in the program.
//!
//! The author and the terms are written into the binary itself (as string constants and, on
//! Windows, in the EXE's version resource) so they travel with every copy. They are also shown
//! to the user in the "ⓒ 라이선스" window. The source is public (source-available), but the
//! copyright is reserved and modification/redistribution are restricted; removing or hiding this
//! notice is prohibited by the licence (see LICENSE.txt).

/// Product (application) name.
pub const APP_NAME: &str = "Dicomcraft-neurospine";

/// Author and copyright holder.
pub const AUTHOR: &str = "윤선진 (Seon-Jin Yoon)";
pub const COPYRIGHT: &str = "Copyright (c) 2026 Seon-Jin Yoon. All rights reserved.";

/// Honest statement of how the software was made — shown to the user and kept in the binary.
pub const MADE_WITH: &str = "이 소프트웨어는 윤선진(Seon-Jin Yoon)이 인공지능(AI)을 실행하여 여러 오픈소스 소프트웨어를 \
융합·활용해 만들었습니다. 포함된 오픈소스의 저작권과 라이선스는 THIRD-PARTY.txt에 있습니다. / This software \
was built by Seon-Jin Yoon by running AI (large language models) to combine and build upon open-source \
software; the licences of the included open-source components are listed in THIRD-PARTY.txt.";

/// Short banner — kept in the binary and written to the audit log once at start-up.
pub const BANNER: &str = "\
Dicomcraft-neurospine\n\
저작자(Author): 윤선진 (Seon-Jin Yoon)\n\
Copyright (c) 2026 Seon-Jin Yoon. All rights reserved.\n\
윤선진이 인공지능(AI)을 실행해 여러 오픈소스를 융합하여 제작 / Built by running AI to fuse open-source software.\n\
프리웨어 · 소스 공개(열람 가능, 오픈소스 아님) · 저작권 보유 · 무단 수정·재배포 금지.\n\
Freeware. Source-available (readable, not open source). Copyright reserved by the author. \
Modification, derivative works and redistribution are not permitted without written consent. \
See LICENSE.txt.\n";

/// The full licence (LICENSE.txt), embedded so it is always available and always shipped.
pub const FULL: &str = include_str!("../../LICENSE.txt");

/// Reference the notice so the optimiser keeps it in the binary, and record it once at start-up.
/// Called from `main`.
pub fn seal() {
    std::hint::black_box(BANNER.as_ptr());
    std::hint::black_box(FULL.as_ptr());
    crate::app::audit(&format!("저작권,{},", AUTHOR.replace(',', " ")));
}
