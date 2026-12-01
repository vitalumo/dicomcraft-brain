# How the original loads and shows DICOM, and what this viewer does instead

Original: `C:\PACSPLUS\PPW 5.1\PacsPlusDV.exe` (32-bit MFC program, DICOM through LEADTOOLS
`Ltdic15u.dll` / `PPDCMU.dll`). Addresses are from Ghidra on that file.

## Loading one image — FUN_0045b250 (0x45b250)

| Rule in the original | Value | This viewer |
|---|---|---|
| A file smaller than `0x800` bytes is not read; `\default.dcm` (FUN_004e7ea0, string at 0x6ddf38) is shown instead | 2048 bytes | Any size is read; a small file only gets a note ("주의") |
| A missing file → `default.dcm` is shown | – | Error card in the pane: "파일이 없습니다" + path |
| `CDcmDataSet::Load` fails → reset, then `default.dcm` is loaded and shown | – | Fallbacks: no preamble, no file-meta header (implicit / explicit LE guessed), cut-off file (header read, remaining pixel bytes used, rest black). Only if all fail: error card with the reason |
| `CDcmLoader::GetBitmap2` fails → nothing is shown, no message | – | Own decoders first (JPEG baseline/extended/lossless, RLE), then dicom-rs (JPEG 2000 …); each frame that still fails is shown black with a note, and the reason is in the problem list |

## Multi-frame merge — FUN_0044d260 (0x44d260)

* Compressed frames are converted by `CDcmCompressor::Convert` into a temporary file whose name
  has "decomp" substituted (string 0x6cbf5c), then re-loaded with `LDicomDS::LoadDS(path, 0x200)`.
  → Here everything is decoded in memory; no temporary files.
* Output buffer = `(bits/8) × rows × cols × frames` of the first image; every frame is `memcpy`'d
  into it with no size check (a differently-sized frame overruns the buffer).
  → Here each frame keeps its own size; frame count is clamped to the data actually present.

## Display

| Item | Original | Source | This viewer |
|---|---|---|---|
| W/L text | `"W/L : %6d / %6d "` | string 0x6cfaf2 | Same format, bottom-left of each pane (width / level) |
| MONOCHROME1 | handled (string 0x6cbfbc) | 0x6cbfbc | Shown inverted (min = white) |
| VOI | LEADTOOLS `ApplyLinearVOILUT` | import names 0x7706e8 | DICOM linear VOI formula (PS3.3 C.11.2.1.2.1) |
| Interpolation | `[Interpolation] Method=1` | PacsPlus.ini | Linear texture filtering |
| Cache size | `[MEMORY] MAXIMUM_MEMORY=1400000` (KB) | PacsPlus.ini | Decoded-image cache budget 1,400,000 KB, oldest evicted first |
| Slice sync | `SlicePositionSyncOnOff=1` | PacsPlus.ini | "위치 동기화" on by default: only panes whose image planes are parallel (normals within ~18°, same Frame of Reference) follow, matched by position along the plane normal from Image Position/Orientation. Axial no longer drags sagittal/coronal |
| Cross-reference (scout) lines | `ViewScoutLine=1`, "Scout Window" | PacsPlus.ini, string 0x6c3f6c | "참조선" on by default: the selected pane's current plane is intersected with every other non-parallel pane's image and drawn as a yellow line with "n/N"; first and last slice of that series drawn thin blue |
| W/L presets | "W/L Preset" menu, values in the database | strings 0x9a87b2, 0x9c2076 | Common CT presets (estimated): Brain 40/80, Abdomen 40/400, Lung −600/1500, Bone 500/2000, Mediastinum 50/350, Liver 60/160 |
| Auto W/L | menu item | string 0x9c3470 | Middle 98 % of pixel values (estimated rule) |
| Reset W/L | menu item | string 0x9c49a4 | "원래대로" / R key |
| W/L drag speed | not found in the exe | – | (value range / 1024) per screen point, at least 0.25 (estimated) |
| Image scroll | wheel | – | one image per wheel notch (20 points), drag in scroll tool: one per 8 points (estimated) |

## Measurements and annotations (round 3)

The first version could draw lengths but never delete them. Features now follow MicroDicom
(`C:\Program Files\MicroDicom\mDicom.exe`, resource strings found with native_strings_find,
evidence ev_a3b93fa1…, ev_235887c8…):

| MicroDicom string (address) | This viewer |
|---|---|
| "Measure Rectangle / Ellipse / Angle" (0x141d009f0, 0x141d00b12, 0x141d00aea) | 사각형 / 타원 ROI (mean, SD, min, max, area, pixel count), 각도 (drag first arm, click third point) |
| "Delete selected measurements and annotations" (0x141d0334a) | Delete key, context menu, 지우기 menu |
| "Delete all … in current image" (0x141d0329e) / "in current series" / "Delete all" (0x141d054c0) | same three commands |
| "Duplicate selected … in all images of the series" (0x141d054c0) | 선택 항목을 시리즈 전체에 복사 |
| "Show meas. and annotations" (0x141bb6852) | 보기 › 측정/주석 표시 |
| "Use millimeters / centimeters" (0x141d06d40) | mm / cm units |
| "Synchronization by zoom / windowing" (0x141d07252) | 동기화 › 밝기/대비, 확대/이동 |
| "Show current line / boundary lines" (0x141d07252) | 참조선: 현재 위치 / 시리즈 처음·끝 |
| "Copy current image to a folder" (0x141d05c4e), "Export DICOM tags to text file" (0x141d0643c) | 현재 화면을 PNG로 저장, 태그를 글자 파일로 저장 |
| PACSPLUS "Magnify Glass Size=1" (PacsPlus.ini) | 돋보기 tool, 260 pt lens at ×2.5 (size/factor estimated) |

Also added: arrow, text, point value, select & move, Ctrl+Z undo (200 steps), Esc cancel, fit / 1:1,
right-click menu (right-drag still does W/L), keyboard tool keys and an F1 help window.
Selection tolerance: 8 screen points (estimated).

## Quantitative MRI (Dixon / IDEAL IQ) and CT HU (round 4)

Data: `D:\dat1\abcd\_cache\2026-11-06\00433774\MR` (GE 1.5 T, `--series-report`):
FatFrac AXL/SAG IDEAL IQ (Image Type `DERIVED\PRIMARY\DIXON\FAT_FRACTION`, 256²),
R2* (`R2_STAR_MAP`), WATER / FAT IDEAL IQ (256²), WATER / FAT / InPhase / OutPhase T2 FLEX (1024²).
The person's earlier Fiji workflow (`README_Dixon_FF.txt`): FF = F/(W+F)·100, FF = (IP−OP)/(2·IP)·100
(valid < 50 %), Siemens FF maps 0–1000 → scale 0.1, multifidus ROI mean/SD/median.

| Rule | Value | Source |
|---|---|---|
| GE FatFrac storage | percent (×1); FatFrac ≈ F/(W+F)·100 pixel for pixel, median ratio 1.00, r = 0.997 | measured on series 13 vs 1301/1302, slice 11 |
| Scale auto-detect | p99 > 150 → ×0.1; max ≤ 1.5 → ×100; else ×1 (overridable) | README (Siemens 0–1000), estimated thresholds |
| Series type | Image Type first (FAT_FRACTION, R2_STAR_MAP, WATER, FAT), then description (FatFrac, R2*, InPhase, OutPhase, _FF, _W, _F, _in, _opp) | DICOM headers above |
| Colour map | shown automatically for PDFF / R2* / T2*; Turbo (default), Fire, grey | design |
| Default range | PDFF 0–100 %, R2* 0–200 1/s (presets 0–50, 0–30, 0–10 %; 0–100, 0–500 1/s) | estimated |
| Underlay | water + fat of the same plane (≤ 2 mm, parallel, same frame of reference), colour alpha 0.65, no colour where W+F < 6 % of its 99th percentile | estimated |
| Partner match | same study, parallel normal (|cos| > 0.95), plane distance ≤ 2 mm, same grid preferred | estimated |
| Linked ROI | an ROI on one pane is drawn on every pane on the same plane with that pane's value | design |
| LIC | 0.0254·R2* + 0.202 mg Fe/g dw, only at 1.4–1.6 T | Wood et al., Blood 2005 |
| In/Out FF warning | mean > 45 %, PDFF > 50 %, mean < 0 or SD > 30 | estimated |
| Audit log | `%LOCALAPPDATA%\DicomViewer\audit-log.csv`: UTC time, Windows user, action (series shown, ROI copied/saved) | design |

## Vendor-neutral detection of colour-capable maps (round 6)

`quant::detect` decides a series' kind in this order and keeps the reason:
1. Modality CT → HU.
2. Image Type (0008,0008) terms: FAT_FRACTION / FF / PDFF, R2_STAR_MAP / R2STAR, T2_STAR_MAP, T1_MAP,
   T2_MAP, ADC, WATER / W, FAT / F, IN_PHASE / IP, OUT_PHASE / OP (GE IDEAL IQ, Siemens Dixon/DWI,
   Philips mDIXON).
3. Real World Value Mapping units (0040,9096 › 0040,08EA, also in shared / per-frame functional
   groups): "%" + fat hint → PDFF, "/s" → R2*, "ms" + T1/T2/T2* hint → that map, "mm2/s" → ADC.
4. Series Description words (FatFrac, PDFF, _FF, R2*, T2STAR, T1 MAP, MOLLI, ADC, WATER, FAT, InPhase, OutPhase …);
   "FAT SAT" is not counted as a fat image.
Colour maps (shown in colour automatically, light-orange series cards with a badge): PDFF, R2*, T2*,
T1 map, T2 map, ADC. ADC stored in 10^-6 mm²/s (p99 > 20) is shown ×0.001. Right-click a series card
to set its kind by hand (kept for this session) or return to the automatic result; the panel and the
card tooltip show the reason. Checked on the 28 series of the GE study: all correct (`--series-report`).

## Analysis module and R2* hiding (round 8)

* Module boundary: Cargo feature `analysis` (default on). `ANALYSIS_BUILD = cfg!(feature = "analysis")`;
  at run time 보기 › "분석 모듈 사용" (saved, logged in audit-log.csv). Off or not built = plain viewer:
  no colour maps, no quantitative panel, no orange cards, no linked ROIs, no derived indices, no R2* hiding.
  `cargo build --no-default-features` builds the plain viewer (checked: builds).
* R2* hiding (PDFF maps only, analysis module): R2* of the same plane (≤ 2 mm) resampled onto the PDFF
  grid; pixels with R2* > threshold get no colour (grey hatch over the anatomy) and are left out of
  the PDFF ROI value (on the image and in the panel, with the count removed). Threshold: automatic
  200 1/s × B0/1.5 (= the "low reliability" cut-off, estimated) or set by hand 20–1000 1/s.
  The on/off choice and threshold are saved, so it applies from the start to every PDFF image.
  Nothing is deleted; switching off shows the pixels again.
* Checked on series 12 / 1200 (GE 1.5 T sagittal): vertebral bodies hidden; test ROI 329 px,
  128 px removed, PDFF 60.4 % → 60.9 %.

## Windows installer (round 9)

`installer\build-installer.ps1` → `dist\DicomViewer-Setup-<version>.exe` (+ `.sha256.txt`), NSIS 3.10
(portable, `%USERPROFILE%\devtools\nsis-3.10`). Version 1.0.0 from Cargo.toml.
* Per-machine install to `C:\Program Files\DicomViewer` (admin), 64-bit Windows only, Korean UI.
* Pages: welcome → notice (not a certified medical device, analysis module for research use, audit
  log, OpenGL 2.0 needed) → components → folder → install → finish (run / read guide).
* Components: viewer with analysis module (required); basic viewer without the module
  (`dicom-viewer-basic.exe`, built with `--no-default-features`, off by default); desktop shortcut;
  ".dcm Open with" entry (OpenWithProgids — the existing default program is not replaced).
* Start-menu folder with the viewer, the guide and uninstall; Add/Remove Programs entry; silent
  install/uninstall with `/S`. Uninstall keeps `%LOCALAPPDATA%\DicomViewer` (audit trail).
* Program icon + version info embedded by `build.rs` (windres from w64devkit; skipped with a
  warning when absent); window icon from `installer\app.png`. Release builds are stripped.
* `THIRD-PARTY.txt`: name, version, licence and source of all 173 bundled crates (cargo metadata).
* The executables only import Windows system DLLs (checked), so nothing else is bundled.

## The crash in the error log

`PPWERRORLOG.TXT` (2026-11-11 12:56:56): unhandled C++ exception 0xe06d7363 with
"[Oracle][ODBC] Invalid transaction state" on the stack, right after `ORA-03135` / `ORA-03114`
disconnects in `Log\20261110-PPW5.log`. That crash came from the database link dropping, not
from a DICOM file. This viewer works from files and folders only (no database), so that cause
does not exist here; a panic anywhere is caught per file and logged to
`%LOCALAPPDATA%\DicomViewer\error-log.txt`.

## Transfer syntaxes found in the original's image store (191 files)

JPEG Lossless SV1 (1.2.840.10008.1.2.4.70) 169, JPEG Baseline (…4.50) 21, Explicit VR LE 1.
All 191 decode in this viewer (`--scan "C:\PACSPLUS\PPW 5.1\Image"`).

## Partial erase, ROI classification and the Bone ROI panel (round 10)

* **부분 지우기 (X)**, right of 지우기 in the tool bar (also in the analysis and Bone ROI panels):
  a round brush (radius in mm, default 3 mm, converted with the pixel spacing) removes the pixels
  under it from every area ROI of the image (or only the selected one). The first cut turns a
  rectangle / ellipse / freehand ROI into a pixel ROI (`Shape::Mask`, may have holes or several
  pieces); one that loses all pixels is deleted. One undo step per stroke (Ctrl+Z).
* **Classification** of each area ROI (`RoiTag`): role (일반 / 척추뼈 / 근육 / 레벨 박스), level
  (T12, L1–L5, S1), side (Rt / Lt / Mid), Anterior / Posterior. Anything not set by hand is automatic:
  * level: the sagittal **level box** the axial plane passes through (plane cuts the box's corners
    in patient space; nearest box centre wins). A level set by hand on the slice's vertebra ROI
    counts for the whole slice.
  * side and A/P: ROI centre of mass vs the vertebra ROI's, in DICOM patient axes (+x = patient
    left, +y = posterior); within 5 mm left-right = Mid. The vertebra ROI is taken from the same
    image, else the nearest parallel plane within 15 mm (any series, same frame of reference).
  Shown on the image (vertebra / muscle ROIs: class + mean only), in the analysis panel's summary
  table and ROI graphs, and as CSV columns role, level, side, ap.
* **Bone ROI panel** (tool bar "Bone ROI", far right of the analysis panel):
  1. draw 척추뼈 / 근육 ROIs freehand on axial slices (several per slice are merged per role);
  2. draw level boxes on a sagittal image (□ box or freehand), next level auto-increments;
  3. zones around the vertebra by exact Euclidean distance in mm (`quant::distance_mm`,
     Felzenszwalb–Huttenlocher): near 0–10 mm and far 10–20 mm (both adjustable), split anterior /
     posterior by the line through the vertebra's centre of mass along the patient's left-right
     axis; limited to the muscle ROIs when there are any. Outlines and A/P line drawn on the image;
  4. PDFF and R2* of each zone (from the image itself or the IDEAL IQ image of the same plane,
     ≤ 2 mm), with the R2* hiding applied to PDFF when on: bar graphs for the current slice and per
     level (pixels of all slices of a level pooled), a per-slice table (click to jump), copy / CSV.
  Sagittal-plane ROI zones are not implemented (axial only, as requested).
* Checked on 00433774 (GE 1.5 T): `--test-bone` places a vertebra, muscles, an erased muscle and a
  level box; FatFrac AXL / R2* AXL / Water and AXL T2 (1024²) + SAG T2 all gave L4 classification,
  zone values from the IDEAL IQ partners, and 503 PDFF pixels removed with R2* hiding on.
