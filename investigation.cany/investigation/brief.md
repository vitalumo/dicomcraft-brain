# Brief

**Question:** How does PacsPlusDV load and display DICOM, where do its frequent load/display errors come from, and how can a rebuilt viewer avoid them?

**Purpose:** Rebuild a robust DICOM viewer for the user (Rust/egui) that opens and displays DICOM without the original's errors.

**Targets:**
- C:\PACSPLUS\PPW 5.1\PacsPlusDV.exe

**Done when:** A Rust/egui viewer builds, opens DICOM files/folders (many transfer syntaxes, multi-frame, odd files) with clear error messages instead of crashes, and passes rebuild_check.
