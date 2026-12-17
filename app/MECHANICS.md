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

## Ribbon, Muscle analysis and Hematoma analysis (round 11)

* **Ribbon** (`src/app/ribbon.rs`) replaces the menu bar and tool bar, Office style: a blue 파일 tab
  (the old File menu) and the tabs 홈 · 측정 · Muscle analysis · Hematoma analysis · 보기, each a
  band of labelled groups (large buttons with icon over label, small buttons stacked three high,
  drop-downs marked with a drawn triangle). Double-click a tab or press ⏶ to fold the band; the
  chosen tab and fold state are saved. Every former menu / tool-bar command is in a tab. The two
  analysis tabs exist only with the analysis module on; the right-hand panels follow the analysis
  tab last used (Muscle: 정량 분석 + Bone ROI; Hematoma: its own panel).
  Icons are limited to glyphs present in the proportional fonts (Ubuntu, Noto Emoji, egui icon
  font, Malgun Gothic); glyphs only in the monospace Hack font (▾ ▴ ◉ ◧ ⇕ ↶) showed as boxes.
* **Muscle analysis** = the existing PDFF / R2* panel (now titled "Muscle analysis"), Bone ROI,
  vertebra / muscle / level-box ROIs, R2* hiding and the band settings, grouped in one tab.
* **Hematoma analysis** (`src/hematoma.rs` rules, `src/app/hema.rs` app side):
  * T1 and T2 series picked automatically from the descriptions (T1 / T2, maps and Dixon images
    excluded, STIR / FLAIR / FLEX / fat-sat ranked lower, same direction as the active pane
    preferred) or by hand; "나란히 보기" puts T1 left, T2 right on the same slice.
  * Pairing: for the image in a pane, the other series' image on the same plane (parallel,
    ≤ 3 mm, same frame of reference); every pixel centre mapped through patient coordinates.
  * Signal ratio to a reference tissue: median inside the 기준 조직 ROI(s) (normal muscle, drawn on
    either image), else the slice's foreground median (flagged). Background = below 5 % of the
    99th percentile on either image. Optional 3×3 median filter (default on).
  * Grades (estimated defaults, adjustable): T1 ≥ 1.25 high, 0.80–1.25 iso, 0.50–0.80 mildly low,
    < 0.50 markedly low; T2 ≥ 1.25 high, 0.80–1.25 iso, < 0.80 low. Rule table: iso/mild-low +
    high = hyperacute (< 24 h); iso/mild-low + low = acute (1–3 d); high + low = early subacute
    (3–7 d); high + high = late subacute (1–4 wk); marked-low + low = chronic (> 4 wk);
    marked-low + high = fluid / oedema / chronic cavity; T2 iso = indeterminate (iso/iso = normal).
    Same input → same output (unit tests reproduce the stage chart).
  * Fat (looks like late subacute): excluded where the same-plane PDFF (IDEAL IQ), or F/(W+F)
    from Dixon water + fat, is above 30 % (adjustable). Tested on 00433774 (fatty paraspinal
    muscle): 50 % left partly fatty muscle as "late subacute"; 30 % removed it.
  * Range: the 출혈 ROI(s) (drawn on T1 or T2) or the whole slice. Result: stage colour map over
    the T1 / T2 image (nearest-neighbour texture), per-pixel hover (T1 ×, T2 ×, grade, stage),
    stacked bar, area / % per class, main stage with age; when stage patterns cover < 20 % of the
    range (background excluded) the headline says so instead of giving an age. ROI labels on the
    image show the main stage. Copy / CSV.
  * Stage table window (기준표) with the rule thresholds and the check of the reference chart
    (theneuroradiologist "Intracerebral hemorrhage: stages on MRI"): T1 / T2 / FLAIR patterns of all
    five stages agree with Bradley (Radiology 1993) and Osborn; its time windows are the wide
    end of published ranges; "chronic" is the hemosiderin rim (a chronic cavity can be T2-bright);
    brain-based, timing less reliable elsewhere; stronger at 3 T, weaker deoxy-Hb darkening on FSE.
* Checks: `--test-hema` (auto pick, side by side, whole slice; `DV_TEST_HEMA="hx0,hy0,hx1,hy1;rx0,ry0,rx1,ry1"`
  adds a hematoma and a reference ellipse), `--tab home|measure|muscle|hema|view`.

## Bone ROI rework, tissue colouring and multimodal auto-draft (round 12)

* **Bone ROI** reworked for muscle fat mapping around the spine:
  * Muscle PDFF / R2* only (whole band to 2 cm when no muscle ROI), split **left / right** of the
    vertebra ROI's centre of mass (in patient coordinates, so image rotation is irrelevant) and by
    **distance band from the vertebra edge**: 0–0.5 / 0.5–1 / 1–2 / 2 cm+ (edges adjustable). The
    exact Euclidean distance transform gives the bands in mm.
  * A **rotatable left/right divider** is drawn on the image (yellow dashed line through the COM,
    A/P drag handles, Lt/Rt labels); drag an end, or use the panel's "기울기" slider (±60°), to tilt
    it to the patient's true anterior–posterior axis. `bone_divider` / `set_divider_angle`.
  * The report reads **one chosen pane**: a "분석할 창 창1..4 / 자동" picker (auto = the pane that has
    a vertebra ROI, which also fixes "the ribbon ROI and the panel aren't linked" — they are the
    same ROIs; the panel just follows the pane with them). That pane gets a **thick yellow box**.
  * Layperson report for the current cut: a Lt/Rt × band table with green→red heat cells, a Lt/Rt
    grouped bar chart, and a plain sentence (e.g. "우측 근육에 지방이 더 많습니다 (좌 … vs 우 …, 차이 …%p)").
    Per-slice / per-level summary collapsible; copy / CSV with side+band columns.
  * Checked on 00433774 (`--test-bone`): L4 slice, Lt 46/65/60, Rt 80/78/72/67 %, verdict and
    yellow box correct.
* **CT · 조직 분석** ribbon tab, toggleable tissue colour overlay (analysis module):
  * CT (`src/tissue.rs`): pixels coloured by Hounsfield unit into 공기 / 지방 / 액체·CSF / 근육·연부조직 /
    디스크 / 뼈 / 금속 with standard default cut-offs (−300 / −30 / 18 / 60 / 130 / 1000 HU, adjustable).
    HU cannot fully separate muscle / disc / skin, so the muscle↔disc split is a guide and skin is
    soft tissue. Legend shows each class's area; click a class to hide it.
  * MRI (`src/app/tissue.rs`): same-plane PDFF (IDEAL IQ) splits 지방 (PDFF ≥ threshold, default 50 %)
    vs 근육, background from low signal. Drawn like the hematoma heat map, with per-pixel hover
    (HU or PDFF + class). Deterministic, cached. Checked on the CBCT ankle and on AXL T1 + FatFrac.
* **Multimodal auto-ROI draft** (Muscle tab, "🪄 자동 ROI 초안"): from the tissue map, connected
  components make an editable **vertebra ROI** (largest central fatty-marrow blob) and **muscle
  ROIs** (muscle components ≥ ~0.8 cm²), tagged so the existing Bone ROI / classification picks them
  up — so the vertebra and muscle ROIs need not be drawn by hand. It is a starting draft to check
  and correct, not a final segmentation (CT HU separates tissues better than MRI). `--test-auto`
  on 00433774 made 18 draft ROIs (vertebra PDFF 83 %, paraspinal muscle 18–26 %).

## Multimodal muscle, safer auto-ROI drafts and saved ROIs (round 13)

* **Multimodal muscle** ribbon tab (`src/multimodal.rs` rules, `src/app/multi.rs` app side), added
  beside the existing analyses without changing them (PDFF / Bone ROI / tissue / hematoma results
  re-checked identical: Bone ROI 좌 61.7 % vs 우 71.7 %, hematoma "범위의 6 %").
  * Four axes on the pane's pixel grid, matched by DICOM geometry: PDFF and R2* (IDEAL IQ, via
    `sample_kind`), T1 and T2 signal (the series chosen for the hematoma analysis, ≤ 3 mm) as ratios
    to a muscle-level reference = median inside the 기준 조직 ROI, else of the pixels PDFF marks as
    lean (< 20 %), else of the whole slice. Any axis may be missing; PDFF is required.
  * Rule (first match): R2* > 150 1/s × B0/1.5 and PDFF < 30 % → 뼈·광물질; T2 ratio > 1.6 and
    PDFF < 15 % → 부종·액체; PDFF ≥ 50 % → 지방, 10–50 % → 지방섞인근육, < 10 % → 정상근육; PDFF says fat
    but T1 is dark (< 0.8), or lean but T1 very bright (> 1.6) → 불확실. Each verdict carries a
    confidence (more agreeing axes = higher); uncertain pixels can be drawn fainter. Estimated
    defaults, adjustable; background = an anatomical signal below 6 % of its 99th percentile.
  * Overlay only on anatomical panes (not over the PDFF / R2* colour maps); hematoma, tissue and
    multimodal overlays are mutually exclusive (the one switched on last wins). Hover shows the four
    values, class and confidence. Panel: axes used, muscle state (inside the muscle ROIs when there
    are any — otherwise labelled as whole-slice soft tissue, which includes organs), class areas,
    thresholds, copy / CSV.
* **Auto-ROI draft** rewritten as one shared routine (`multi::draft_rois`, unit-tested) used by the
  Multimodal tab and by the Muscle tab's "자동 ROI 초안" (CT: bone HU; MRI: multi-axis classes).
  The first version took "the largest central fat blob" as the vertebra; on 00433774 (no marrow
  signal at this level: sclerosis or metal) that was the whole surrounding fat, so the reported
  "vertebra PDFF 83 %" was wrong. Now, in order: a hand-drawn vertebra ROI (kept, used as centre)
  → a compact central marrow blob of 4–30 cm² that does not touch the image border → a compact
  central region without signal (4–45 cm²) → no guess, with a message to draw the vertebra.
  Muscle = muscle-class pixels within 85 mm (adjustable) of the vertebra centre, 3×3 majority
  filter, ≥ 1 cm², largest eight. Drafts are tagged `auto`: running again replaces only the draft,
  one undo step, short labels on the image. Still a draft: vessels and organs near the spine can be
  included and must be corrected by hand.
* **ROIs are kept between sessions** (`src/roi_file.rs`): all annotations of file-based images are
  written to `%LOCALAPPDATA%\DicomViewer\rois.ron` (shapes + classification, pixel masks
  run-length encoded; temp file + rename) when changed (eframe's periodic save, on exit, on
  "모두 닫기", 파일 › "측정·ROI 지금 저장") and read at start; a damaged file is copied aside, not
  overwritten. Images are identified by file path + frame, so moved files lose their ROIs.
  "전체 지우기" now clears only the images that are open; "모두 닫기" no longer discards ROIs.
  Not loaded or saved in the screenshot checks. `ron` was already in the build (eframe storage).
* Other fixes found in the review: the "자동 ROI 초안" icon was a glyph missing from the fonts (shown
  as a box); automatic drafts piled up on repeated clicks and needed one undo per ROI; the saved
  ribbon tab did not restore its panel for the new tabs.
* Checks: `--test-multi` (overlay + panel), `--test-multi-auto` (draft → Bone ROI report),
  `--tab multi`; 20 unit tests.

## Whole-series auto-ROI and version 1.1.0 (round 14)

* **시리즈 전체 자동 ROI** (Multimodal tab "시리즈 전체", Muscle tab, and the panel): drafts every
  image of the pane's series with the same per-image routine (`draft_current`). Images decode in
  the background, so it runs as a job (`AutoJob`): a few images per frame (≤ 30 ms), progress and
  cancel, the window stays usable. A slice where no vertebra is found is retried at the end with
  the vertebra centre of the nearest slice that had one, and then gets muscle ROIs only (the Bone
  ROI report needs a vertebra ROI, so those slices are not in it). Slices without an IDEAL IQ image
  on the same plane are skipped and counted with the reason. "초안 지우기" removes only the
  automatic drafts of the series. Checked on 00433774 AXL T1 (32 slices, IDEAL IQ 22 slices):
  20 slices drafted (166 ROIs), 8 of them muscle only, 12 skipped for lack of an IDEAL IQ slice.
* Version 1.1.0 (ribbon, hematoma / tissue / multimodal analyses, Bone ROI rework, saved ROIs).

## Slice-sync fix for mixed-direction series, 3-D tissue view (round 15)

* **Sagittal and axial CT panes moved together** (Siemens study 00225917, "SAG iMAR" /
  "Spine AXL2 iMAR"): these MPR series each contain one stray image of another direction (the SAG
  series holds an axial reference image and the AXL series a sagittal one; Image Orientation
  variants per series printed with pydicom). Position sync looked in the other pane's series for
  "the nearest image parallel to the one I moved to", found that single stray image and jumped to
  it. Rule now (`sync_target`, unit-tested): a pane follows only when the image it is *showing* is
  parallel to the source image; then it goes to the nearest parallel plane. The "first / last
  image of the series" reference lines are likewise taken among the images that face the same way
  as the current one, and now obey their own on/off setting.
* **3D 조직 보기** (CT·조직 분석 tab, `src/app/vol3d.rs`): surface of the chosen HU tissue classes
  (default bone) of the CT series in the active pane, turned with the mouse.
  * Memory: the volume is never held. The series is walked slice by slice (three reduced slices in
    memory), keeping only surface voxels — selected voxels with a non-selected 6-neighbour — at
    10 bytes each (position in 0.1 mm as i16 × 3 relative to the centre, normal i8 × 3 from the HU
    gradient in patient space, class). Sampling grid ≈ 192 / 288 / 512 across (빠름 / 보통 / 정밀);
    more than 3 000 000 points (30 MB) restarts one step coarser. Closing the window frees the
    points and the texture. Built as a background job (≤ 25 ms per frame) with progress.
  * Only the images that face the same way as the one shown are used, ordered along the normal
    (so the stray reference image is ignored); positions come from each slice's DICOM geometry
    (gantry tilt and oblique stacks are handled).
  * 침대 제거 (default on): per slice only the largest connected non-air region (the body) is kept,
    which drops the couch (it has bone-like HU) and anything else separated by air.
  * Renderer: software, orthographic, yaw about the body axis + pitch, depth buffer, splats sized
    by the sampling step, two-sided Lambert shading from the stored normals; re-rendered only when
    the view changes, every second point while dragging a large cloud.
  * Checked on 00225917 Spine AXL2 (270 slices, 844 × 512): spine, ribs and pelvis, 267 000
    points ≈ 3 MB at 보통; without 침대 제거 the couch appeared as flat plates.

## Spine X-ray ribbon and GPU volume rendering (round 16)

**Spine X-ray** (`src/xray.rs` rules + tests, `src/app/xr.rs` UI). The user outlines the femoral
heads (a circle is least-squares fitted to the outline), vertebral bodies (free ROI with a level)
and the S1 endplate (line) on a standing AP and lateral film. Reported: head diameters, which
lateral head is on the tube side (the larger one), the ratio expected from the AP film
(`1 + (D/R)_AP · r_tube / SID`, needs no calibration) and the pelvic rotation that would explain a
smaller ratio, coronal pelvic obliquity, PI / PT / SS, vertebra tilt and size, Cobb-type angles,
and a schematic 3-D model (oriented boxes + spheres) from bodies drawn with the same level on both
films. Limits stated in the panel: equal heads cannot be named right/left from size alone; EOS
(slot scanning) is not a cone beam, so the ratio reading is switched off for it; sizes are at the
detector plane; axial rotation of a vertebra is not recoverable from two outlines.
New roles `FemoralHead`, `Endplate` are appended to the saved-ROI role table. Checks: `--test-xr`
with `DV_TEST_XR`.

**Volume 3-D** (`src/app/volren.rs`, presets in `src/volprops.rs`). The CT series is a 16-bit-float
3-D texture; a fragment shader ray-casts it (trilinear sampling, transfer-function lookup,
gradient shading, front-to-back compositing with early termination, per-pixel jitter) — the method
of 3D Slicer's Volume Rendering / VTK's GPU ray-cast mapper, re-implemented here; no Slicer or VTK
code is linked. The transfer-function numbers are 3D Slicer's CT presets (`presets.xml`; regenerate
with the script noted in `volprops.rs`) — the Slicer License is shipped in THIRD-PARTY.txt
(`installer/licenses/3D-Slicer-License.txt`). Slices go to the card as they are read, so main memory never holds the volume
(2 bytes per voxel of video memory, at most 120 M voxels, larger series reduced in-plane). Series
with two images per position are reduced to one per position. The view replaces the image grid
(side panels hidden by default, optional OS fullscreen). Needs OpenGL 3.3 / ES 3; otherwise a
message points to the older point-cloud "표면 3D". Checks: `--test-vr` with `DV_TEST_VR=<preset>`.

## CT Brain ribbon (round 17)

**CT Brain** tab, right of CT·조직 분석 (`src/brain.rs` rules + 6 tests, `src/app/brain.rs` UI). Stored
tab number 8 (appended, older saved numbers keep their meaning). `--test-brain` (works on the
built-in head phantom; `DV_TEST_BRAIN_AGE=72` sets the age), `--tab brain`.
* Segmentation without template or learned model: 3×3 median → bone (HU ≥ 300) widened by 1 px →
  flood from the border = outside → largest enclosed soft-tissue region (≥ 10 cm²) = intracranial
  cavity ("the skull is a jar"). Slices with an open ring (skull base, foramen magnum) are left out
  and counted in a caution. Inside: CSF −10–15, brain 15–60, hyperdense 60–100, calcification ≥ 100 HU
  (adjustable). CSF regions reaching within 10 mm of the inner table (or < 20 mm²) = sulci/cisterns,
  the rest = ventricles.
* Evans index without landmarks: cavity long axis (second moments, sign from the DICOM orientation,
  falls back to it beyond 35°) = AP axis; frontal horn width = widest bilateral ventricle extent in
  the anterior half of the ventricles; inner skull = widest cavity extent, same slice and
  direction; series value = slice with the widest horns. Both lines drawn on the image (★ on that
  slice). Rotation by 15° changes the index by < 0.02 (test).
* Series job (≤ 25 ms per frame, progress), restarts by itself when settings or the active CT
  series change. Volumes = Σ area × median slice spacing. BPF = (brain + hyperdense) / cavity.
* Built-in references (offline): EI > 0.30 (Evans 1942; Relkin 2005 iNPH guidelines); Brix 2017
  age/sex 97.5th percentiles 65–84 y (0.34/0.32, 0.36/0.33, 0.37/0.34, 0.37/0.36); 101 healthy-group
  BPF means from Vågberg 2017 Table 1 (BPV/ICV rows kept in its pooled analysis). The paper gives
  no coefficients, so the curve is this program's √n-weighted quadratic through those points and
  the band is ±2 SD of study means (method spread, not a person-level range). Cauley 2020 (CT BPF,
  n = 354) cited, not plotted (coefficients not verified).
* Reading = a 2×2 rule table (EI above cut-off × BPF below curve − 2 SD) → normal / hydrocephalus
  pattern / both (ex vacuo vs hydrocephalus) / atrophy; every rule is listed with its inputs.
  Ventricle share of CSF and periventricular ΔHU are shown but not used (no validated cut-off).

## CT Brain: skull closing, hemorrhage, ABC/2, midline shift (round 18)

* Open skull rings (skull base, burr holes): closing of the bone mask by 3 / 5 / 8 mm with
  geodesic grow-back, accepted only when the cavity it gives agrees with the neighbouring closed
  slice (centre within 30 mm, area ≤ 1.3×); a second pass carries this outward slice by slice, so
  the posterior fossa is counted. Slices rescued this way are counted separately in the totals.
* Hemorrhage (`src/bleed.rs`, 4 tests): voxels 44–100 HU inside the cavity joined in 3-D
  (6-connected, union-find). Each group goes through the rules in order and the first one that
  applies names it: too small (< 0.1 mL) → faint (mean < 50 HU) → calcification (touches
  ≥ 100 HU) → rim of the cavity (thin shell ≤ 2 mm) → falx (thin, on the midline) → extra-axial
  (touches the inner table, crescent) → intraventricular → subarachnoid (in sulci) → ICH. Only
  extra-axial / IVH / SAH / ICH are counted; the rest are listed as excluded with the rule.
* Volume = voxel count × voxel volume. Automatic ABC/2 on the slice of largest area: A = longest
  chord (Feret on the convex hull), B = widest extent perpendicular to A, C = slices × spacing
  (and the commonly used weighted C); both are drawn on the image. The voxel / ABC/2 difference is
  shown (ABC/2 assumes an ellipsoid: a cylinder reads 2/π ≈ −36 %, an irregular clot more).
* Midline shift: septum (gap between the frontal horns) against the ideal midline (cavity long
  axis), the largest over the series. Guideline checks: acute SDH thickness > 10 mm or MLS > 5 mm
  (Bullock 2006, checked in the PDF); ICH ≥ 30 mL (Hemphill 2001, original not verified here, so
  marked).
* Panel: candidate table, guideline checks, voxel vs ABC/2 bars, excluded list; copy text and CSV
  include MLS and every candidate with its rule.

## CTA tab (round 19)

**CTA** tab, right of CT Brain (stored tab number 9). Any region — head, neck, trunk, legs.
`--tab cta`; `--test-vr` with `DV_TEST_CTA=1` (grey MIP) or `=bone` (bone removed) opens the 3-D
check, also on the built-in phantom. Rules in `src/vessel.rs` (4 tests), UI in `src/app/cta.rs`.
* 3-D: the GPU ray caster of round 16 (3D Slicer's method and presets, re-implemented — no Slicer
  code linked) gained a grey MIP with a window (default 300/800 HU) and bone removal while loading.
  "ROI만 3D로" crops the volume to the rectangle / ellipse ROI on the shown slice (selected one,
  else the last) and to the start / end slices set in the ribbon. The ordinary 3-D button resets
  the CTA mode.
* Bone removal: cortex ≥ 700 HU (adjustable; a contrast lumen is usually 200–600 HU), plus marrow
  holes of 1–40 cm² enclosed by cortex (vertebral bodies, long-bone shafts) — the transverse
  foramina (< 1 cm²) and the cranial cavity (≫ 40 cm²) are not filled — widened by 1.5 mm for the
  partial-volume halo. Vessels running within that distance of bone are cut with it: the limit of
  threshold bone removal without a non-contrast or dual-energy scan.
* Cross-section: every point annotation on the series is a site. Start at the brightest 3×3 mean
  within 2 mm of the click (below 900 HU), grow the region above the half-maximum edge
  ((lumen peak + median of the ring 1–3 mm outside) / 2, iterated 4×), calcium (≥ 1.5 × peak) not
  lumen. Area, area-equivalent diameter, minimum caliper (true diameter of a round vessel cut
  obliquely) and maximum diameter; "경계 불분명" when the search radius (25 mm, adjustable for the
  aorta) is reached. One site can be the reference: % diameter (minimum diameters) and % area
  stenosis against it (NASCET-style for the carotid: normal distal ICA as reference). 50 / 70 %
  colours are the usual grade limits, not checked against an original here.
* Limits: measured on the acquired (axial) plane — no centerline or curved reformat yet; small
  vessels (< 3–4 pixels) read large from partial volume; stents and metal not handled.

## Cognition view, 3-D midline, hand-placed Evans, legend placement (round 20)

* CT Brain stacks the analysed slices into a volume (`src/cog.rs`: HU + classes, ≤ 256 px
  in-plane) while it walks the series.
* Midline: one midsagittal plane for the whole head, by mirror symmetry of the intracranial cavity
  (share of cavity voxels whose reflection is cavity; coordinate search over in-plane angle, tilt
  and offset, rotations about the cavity centroid; start = mean of the per-slice long axes). Each
  slice's ideal midline and septum shift come from that plane. Test: an ellipsoid turned 8° and
  shifted 5 mm with asymmetric content inside → angle within 1°, offset within 1 mm. Panel shows
  the symmetry score of the plane vs the per-slice axes and the plane's tilt.
* Hand-placed Evans: [이 영상에서 직접 조정] starts from the slice's automatic lines; 7 draggable
  markers (frontal horn ends, inner skull ends, midline front/back, septum). The result replaces
  the Evans index and the midline shift everywhere (`run.totals`; `run.auto_totals` keeps the
  automatic values, [자동으로 되돌리기]). The 5 slices with the largest automatic index are
  listed to jump to. Kept across a recalculation of the same series.
* Panel mode "인지기능 관련 소견": cards with traffic lights and the rule on hover — global
  atrophy (BPF vs age), Evans, callosal angle, MTA (visual 0–4, Claus 2017 CT cut-offs by age:
  < 65 ≥ 1.0, 65–74 ≥ 1.5, ≥ 75 ≥ 2.0), white matter ΔHU (reference only), treatable causes
  (hemorrhage candidates, MLS > 5 mm, hydrocephalus pattern), MMSE / MoCA scores typed in (no
  judgement). States that CT cannot diagnose dementia or its cause.
* Coronal reformat (MPR) perpendicular to the cavity's AP axis, default position = ventricles'
  centre of mass (posterior commissure approximated), slider ±50 mm. Callosal angle = 180° − the
  two lateral-ventricle roof slopes (lines fitted to the upper boundary over the medial half of
  each ventricle); values outside 30–170° or roofs rising laterally are "측정 불가". Ishii 2008
  cited; the 90° cut-off is marked unverified. CSF-by-height profile for DESH, shown only.
* On-pane legends go into the empty margin beside the image (left when a colour bar is on the
  right); with no room, a compact form above the lower-left W/L text.
* Checks: `--test-brain` with `DV_TEST_BRAIN_COG=1` (cognition view) or `DV_TEST_BRAIN_MANUAL=1`
  (hand-placement on the Evans slice).

## Fracture tab: vertebral compression fractures; Evans markers; drawn skull (round 21)

* `src/spine.rs` (`analyze`): axial CT → volume (`SVol`, ≤ 320 px in-plane) → per slice the
  largest bone (≥ 180 HU) component within 35 mm of the body midline behind the centre; its
  front 40% is taken as the vertebral body. The centre line is smoothed (median + mean, ± 15 mm
  front–back, ± 5 mm left–right) so a collapsed body does not pull the line forward.
* Curved sagittal reformat along the line (6 mm slab). Discs are profile minima ≥ 25 HU below
  their neighbours, ≥ 15 mm apart; a body lies between two discs (15–60 mm). Front/back walls
  from the HU profile; heights Ha/Hm/Hp at 15/50/85% between them, edge = halfway between body
  and disc HU.
* Deformity = max(1 − min/max of the three heights, 1 − max / median max height of up to two
  neighbours each side). Grade 0 < 20%, 1: 20–25%, 2: 25–40%, 3: ≥ 40% — Genant 1993 height
  criteria as quoted in reviews (original not checked); the area criterion is left out. Kind:
  wedge / biconcave / crush / posterior.
* Levels are not counted automatically: the user names the top body (C1…S1) and the rest follow.
* `src/app/fracture.rs`: job reads ≤ 25 ms per frame; panel with the reformat (click a body to go
  to its middle axial slice), table, copy; axial overlay marks the centre-line point and level.
* Evans markers: after analysis the automatic horn/skull/midline points of the shown slice are
  draggable; the first drag copies them into a hand-placed measurement. Test hook
  `DV_TEST_DRAG=1` drags marker 0 through egui's input (`raw_input_hook`); `DV_MARKER_LOG`
  writes the marker positions.
* Open skull ring: role `Skull` ("두개 안쪽 경계", ribbon ✏ 두개 경계 그리기, free-hand or
  ellipse). For a slice with such an outline the analysis uses its HU with the outline burnt in
  as bone and outside set to air; outlines are part of the run signature, so drawing or deleting
  one re-runs the analysis.

## Cognition view: native coronal series (round 22)

* `cog_coronal_series`: CT series of the same study (else the same patient) whose plane normal is
  within ~37° of anterior–posterior (|n·y| > 0.8, from Image Orientation), slices sorted back →
  front. Source menu: automatic (first such series, else the reformat), the reformat (MPR), or
  any listed series.
* The run's axial frame in patient space (`cog_ax_frame`): cavity centre and anterior direction of
  the Evans (or middle) slice through its DICOM geometry. Automatic slice = the coronal plane
  nearest the ventricle centre (the MPR's automatic position); a slider picks any other.
* `cog_native_coronal`: the slice resampled to square pixels, patient right on the left, head up,
  u = 0 where the axial cavity centre projects. Ventricles: the slice's own CT Brain analysis if
  its skull ring is closed (or a "두개 안쪽 경계" outline is drawn on it); otherwise CSF of this
  slice within one slice spacing (≥ 3 mm) of the axial volume's ventricles. The callosal angle and
  the MTA view then use this image.
* Check: `DV_TEST_DEMO_COR=1` adds a coronal series of the demo phantom; with `--test-brain` and
  `DV_TEST_BRAIN_COG=1` the view picks it automatically.

## Hand-placed Evans on several slices; NIfTI export and re-import (round 23)

* Bug fixed: the hand-placed Evans measurement was one slot. Dragging the automatic markers of a
  second slice started a new measurement and threw the first away, and a run of another series
  (or switching the active pane to it) cleared it. Now `BrainState::manual` holds one entry per
  (series, slice); a run keeps them. Series Evans = the slice marked ★ [대표로], else the largest
  hand-placed index; midline shift = the largest hand-placed shift. Each slice can be reset to its
  automatic lines or deleted on its own; [모두 자동으로 되돌리기] clears the series.
  Check: `--test-brain` with `DV_TEST_BRAIN_MANUAL=1 DV_TEST_BRAIN_MULTI=1 DV_MULTI_LOG=<file>`.
* NIfTI (`src/nifti.rs`, 2 tests; `src/app/nifti_io.rs`): Home [💾 NIfTI 저장], CT Brain
  [결과 NIfTI 저장] and the File menu save the series of the active pane:
  `name.nii.gz` (slices parallel to the shown one, sorted along the normal; int16 when every value
  is whole, else float32; sform and qform in RAS from the DICOM LPS geometry, the slice step from
  first to last position so a gantry tilt is kept), `name_brain.nii.gz` (uint8: CT Brain classes
  1–6, counted hemorrhages 10+), `name_roi.nii.gz` (uint8, one value per area ROI) and
  `name.json`. The JSON (also in a header extension, code 6) has the source (patient, study,
  series), slice → file / frame, every annotation (shape, role, length / area), the CT Brain totals,
  every slice's Evans lines (automatic, or hand-placed with `manual: true`) and the hemorrhages,
  and the label meanings.
* Opening a `.nii` / `.nii.gz` (File open, folder, drag): read as a series of the same patient /
  study (from the JSON), so it sits beside the original; any other NIfTI-1 opens as its own study.
  The saved annotations come back on its slices, with the hand-placed (and the series) Evans lines
  as plain measurements and a "저장본 Evans" note; hand-placed Evans become editable markers again
  once CT Brain runs on the file. Not re-imported when the file's images already have annotations.
  Check: `DV_TEST_NIFTI=<path.nii.gz>` (with the manual check) writes the files; open the file
  with `--test-brain` to see it restored.

## Callosal angle on real coronal images; continuous HU view; scan-relative blood thresholds (round 24)

- Callosal angle (`cog::callosal_angle`). Each side's roof is the top edge of that side's
  ventricle component (mask closed by ~1 mm; native series re-judged on 0.75 mm box-mean HU
  near the ventricles). The roof's apex — its highest column — must lie within 8 mm of the
  midline, otherwise the plane shows no callosal angle (frontal horns pointing up, trigones far
  apart). When both roofs are flat or rise towards the side, the result is `flat`: shown as
  "≥ 170° (지붕 평탄)", the opposite of the narrow iNPH angle, never as a number.
- Plane position: a calcified pineal (≥ 120 HU, within 5 mm of the midline, mid-height, 45 mm
  behind to 10 mm in front of the cavity centre) puts the plane 5 mm in front of it (posterior
  commissure); without one, the ventricles' centre of mass. The automatic plane searches for a
  measurable angle (±9 mm with a pineal, else −30…+12 mm) and falls back to the nearest flat one.
- Phantom ventricles now have roofs falling ~38° beside a 3 mm septum (demo angle ≈ 105°).
  Checks: `DV_COR_DUMP=<png>` (`DV_TEST_COR_SRC=mpr` for the reformat), `DV_COR_SWEEP=<png>`
  (12 native coronal slices with lines).
- Blood thresholds follow the scan. `brain::parenchyma_ref` = median HU of brain + hyperdense
  voxels (per-slice 1-HU histograms); the shift above the typical 33 HU (0–20) raises both the
  voxel threshold (44) and the mean threshold (50). Each slice also uses its own median when
  higher (0–25): beam hardening between the petrous bones lifts the posterior fossa 10–20 HU.
  Never lowered (anaemia is a reason to look yourself, not to lower the rule for everyone).
- Rim rule: a group ≥ 50 % within the 2 mm shell whose 90th-percentile depth is ≤ 3.5 mm is
  skull rim (a few deep voxels no longer make the whole rim an extra-axial bleed); a group ≥ 50 %
  on skull-base slices (ring had to be closed), ≥ 40 % in the shell, p90 depth ≤ 8 mm is rim
  (beam hardening), with a note to check a posterior-fossa subdural yourself.
  On the 2025-10-21 test head CT: 218.8 mL of "hemorrhage" → 1.3 mL (small frontal spots).
- HU 연속 보기 (ribbon): inside the cavity, one red hue whose lightness and opacity follow a
  logistic centred at 52 HU (after the slice shift): < 18 HU clear, brain a faint veil
  (alpha ~25 at 35 HU), 55–90 HU bright, > 100 HU neutral grey. 3×3 mean (cavity only) against
  noise. A colour bar on the pane labels the ranges in this slice's HU; counted bleeds get their
  kind and mean HU. Intra- vs extra-axial is by location (bleed rules), not HU.
- Panel "HU 범위 · 감별 참고 (문헌)": blood HU vs haematocrit (New & Aronow 1976), SDH ageing,
  intra/extra-axial shapes, hypertensive ICH sites and PRES, dialysis (anaemia, SDH risk,
  atrophy, calcification), glioma limits on NCCT, periventricular low density (iNPH,
  transependymal oedema, small-vessel disease, GBM) — what NCCT HU can and cannot tell.
  Check: `DV_TEST_HU=1`, `DV_GO_BLEED=<n>` (jumps to bleed n, prints its rule), `DV_PREF_LOG=1`.

## Infarct (DWI) tab: acute infarct from DWI + ADC (round 25)

Data: brain MRI 00342473 (GE 3 T): Se 6 "Ax DWI ALL b1000" (58 images = 29 b1000 + 29 b0,
interleaved by instance; b-value only in GE (0043,1039)), Se 650 "ADC (10^-6 mm?s)" (Image Type
`DERIVED\PRIMARY\DIFFUSION\ADC`, same 256² grid), Se 3 AXL T2 FLAIR (1024², same planes).

- b-value per image: (0018,9087), else GE (0043,1039) first value (−10^9 on newer software),
  Siemens (0019,100C), Philips (2001,1003). Kept per file (`Item::b_value`, `Series::stack_bvals`).
- Series choice (`infarct::pick`): DWI by name (dwi/diff/trace/b1000…) and b ≥ 500, axial,
  +3 when an ADC shares its grid; ADC by Image Type / name / map kind (eADC, exp, FA excluded);
  FLAIR axial, parallel to the DWI, pre-contrast preferred. Ribbon: DWI ▾ / ADC ▾ / FLAIR ▾ (pane
  series, study series, "ADC 계산" = ln(S0/Sb)/b from the DWI's own b0).
- 창에서 인식 (2×2): series in the panes, headers first; else image content of a middle
  high-b image: CSF/median ratio (DWI b1000 1.21, ADC 2.97, T2 2.6, FLAIR 1.5, T1 1.1–1.3 on
  this study). A CSF-dark + CSF-bright (ADC units) pair on the same grid is DWI + ADC (a T1 is
  CSF-dark too but has no partner). Check: `DV_TEST_INFARCT_PANES=1 DV_TEST_INFARCT_CONTENT_ONLY=1`
  with `--layout 2x2 --pick …` (T1 decoy in pane 1 → DWI Se 6, ADC Se 650).
- Without b-value tags: two images at a position → the brighter is b0 (b = 1000 assumed).
- ADC / FLAIR / b0 are resampled onto the high-b planes (box average, ≤ half a slice spacing);
  ADC units from the brain median (×1, ×1000, ×10^6 → ×10⁻⁶ mm²/s).
- Brain mask: Otsu of the 3×3-smoothed slice, at least 0.4 × the volume Otsu (brain is the
  brightest large tissue at b1000), × 0.55; 4-connected parts ≥ 8 % of the largest that are
  ≥ 50 % parenchyma-range ADC (450–1250; temporal lobes and cerebellum kept, eyes / sinuses /
  face not); holes filled; 2 mm rim removed; ≥ 15 cm² and ≥ 45 % parenchyma per slice; one blob:
  from the largest slice outwards, stop at an empty slice or an area jump > 1.35× + 300 px
  (face at the skull base, dark vertex slices). On 00342473: slices 6–25 of 29 analysed.
- Reference per slice: median DWI and ADC of mask voxels with ADC 400–1300.
- Symmetry axis: common tilt (±12°) from slices ≥ 60 % of the largest, centre per slice, by
  mirror difference of the normalised DWI.
- Voxels: seed DWI ≥ 1.5× and ADC < 620 (RAPID core, Purushotham 2015); grow DWI ≥ 1.25× and
  ADC < max(700, 0.75 × reference); shine-through DWI ≥ 1.6× with ADC ≥ 0.95 × reference.
  3-D 26-neighbour groups; a lesion needs ≥ 3 seeds and ≥ 5 voxels.
- Score (100 − penalties): mean ADC ≥ 620 −15; rADC vs mirror ≥ 0.8 −25, ≥ 0.9 −55, none −10;
  skull-base slice (< 55 % of the largest area) with > 40 % of voxels within 4 mm of the edge
  −35, else > 60 % at the edge −15; mirror position also restricted (≥ 30 %) −20; b0 < 0.5×
  −30; ≤ 8 voxels on one slice −15. ≥ 70 likely, 45–69 suspect, < 45 artefact (hidden unless
  shown). FLAIR lesion / mirror < 1.15 = DWI–FLAIR mismatch (≤ 4.5 h possible; WAKE-UP is
  visual, the number is estimated).
- 위치 확인: a click on any parallel pane (DWI, ADC, FLAIR, T2) is mapped through patient
  coordinates to the DWI grid; 3×3 means of DWI ratio, ADC, mirror ADC (5×5), b0, FLAIR give
  restriction / shine-through / ADC-only / high ADC / normal / signal void / outside brain.
- Overlay: lesion voxels drawn as quads through the geometry, so DWI, ADC (shown grey in
  2×2 배치) and the 1024² FLAIR get the same outline.
- Slice sync: with several images at one position (b0 / b1000, echoes) the one nearest the
  current index is taken, so a b0 pane stays on b0.
- Result on 00342473: no restricted lesion (the study's own DEEP:NEURO series: abnormality
  0 %). Before the 3-D and parenchyma rules: 121 "lesions", all in the face / neck slices 1–4
  and the dark vertex slice 26. Sensitivity on the real anatomy: synthetic lesions
  (`DV_INFARCT_INJECT="x,y,z,r;…"`, DWI ×1.8, ADC ×0.5) at (170,140) z20 r3 → 0.30 mL, 100;
  cerebellum (100,165) z7 r4 → 0.66 mL, 100; (150,150) z8 r4 at the 4th-ventricle edge → 65
  (suspect). Command line: `--infarct-report <folder>` (`DV_PROBE=x,y,z`, `DV_INFARCT_PNG=<dir>`,
  `DV_INFARCT_CONTENT=1`). App check: `--test-infarct` (`DV_TEST_INFARCT_LAYOUT=1`,
  `DV_TEST_INFARCT_PROBE=x,y,z`).

## Infarct list and ADC gauge; MRI 3D tab (round 26, 1.11.0)

Data: brain MRI 00342473 (GE 3 T) again. A user saw a bright DWI area but the tab reported
nothing: inside the analysed brain the brightest smoothed DWI is 1.48× the slice's normal
parenchyma (slices 6–25), below the seed (1.5×) and the old shine-through level (1.6×).

- DWI high signal without restriction: any voxel ≥ `RDWI_HIGH` 1.3× (and not a seed / grow
  voxel) is class 3, ≥ 12 voxels → listed as "DWI 고신호 · T2 shine-through". On this study:
  12 spots of 8–32 mm², ADC 722–1040 (mostly cortical edge). Shown by default (list + yellow
  overlay); the ribbon checkbox still hides them.
- List order: largest area on one axial cut first (`Lesion::peak_area_mm2` = voxels on the peak
  slice × pixel area); ties by restriction, score, volume. Column "단면 mm²", also in the copy.
- ADC gauge (`infarct::ADC_ZONES`, ×10⁻⁶ mm²/s): < 620 core (red), 620–700 borderline
  (orange), 700–1100 normal parenchyma (green), 1100–1400 mild increase (light blue),
  ≥ 1400 increased / CSF (blue); scale 0–2400. Point check: large gauge in the panel (▼ the
  point, white tick = slice's normal parenchyma, cyan = opposite side), small gauge beside the
  marker on every pane. ADC numbers in the list take the zone colour.
- Still open: slices below the brain blob (here 1–5: lower cerebellum / brainstem) are left
  out of the analysis, so a lesion there is not listed.

MRI 3D tab (`app/loc3d.rs`, plain viewer too):
- Series plane from the image normal (largest LPS component), ≥ 80 % of a series' images
  (a 3-plane localizer has none). Weighting from the description: FLAIR, T2* (gre/swi/ffe),
  T2, T1 (also mprage/bravo/spgr/vibe/tfe). Left out: localizer, DWI/ADC (b ≥ 50), TOF/MRA,
  perfusion, DTI.
- Auto pick per plane: preferred weighting (T2 or T1, ribbon), then T1/T2, FLAIR, others, T2*;
  pre-contrast first; more images first. Pane 4: another axial of a different weighting
  (FLAIR first). On this study: AX T2 PRO, COR T2 PRO, SAG T1 FSE (no sagittal T2), AXL T2 FLAIR.
- 3D 위치: click → `Geom::to_patient` of the clicked image; each other visible pane with the
  same Frame of Reference goes to its image (parallel to what it shows) with the smallest
  point-to-plane distance, inside the image before outside, nearest the current index among
  ties. Marker: solid ring + ticks when the point is within half the slice spacing of the
  shown plane, dashed ring + distance otherwise; optional cross-hair. Panes of another frame of
  reference are not moved. Coordinates shown as R/L, A/P, S/I mm.
- Check: `DV_TEST_LOC3D="0.62,0.45" dicom-viewer <folder> --test-loc3d --screenshot out.png`
  (click at that fraction of pane 1's image; `DV_TEST_LOC3D_WEIGHT=t1` prefers T1).

## Opening from Explorer; one window; date / hospital time line (round 27, 1.12.0)

- **Explorer menu** (installer section "탐색기 오른쪽 클릭 메뉴"): `Directory\shell`, `Directory\Background\shell`
  and `*\shell` verbs under HKLM\Software\Classes, key `DicomViewer`, `MultiSelectModel=Player`. A folder is passed
  as is (scanned recursively, as before). A file goes through `--folder-of FILE`: the file plus every file in the
  same folder (not sub-folders) that `looks_like_dicom` or is NIfTI, so a stray .txt/.jpg does not end up as a
  read error. The .dcm "open with" commands use `--folder-of` too. On Windows 11 these classic verbs sit under
  "Show more options"; a top-level entry would need a packaged IExplorerCommand.
- **One window** (`single.rs`): Explorer starts one process per selected item. Each start with paths first tries
  to hand them to a running copy over TCP 127.0.0.1:47613 (47614 for the basic build): text protocol, a magic
  line, `open\t<path>` lines, optional `focus\t<path>`, `end`; the receiver answers `OK`. With no answer it
  tries to bind the port itself; several copies started at once race, the loser retries for up to 3 s. A copy
  that cannot forward or bind opens its own window. Starts with no paths, `--new-window`, `--screenshot`,
  `--pick` or any `--test-*` never forward. The receiving window un-minimises and takes focus.
- **Focus**: after each scan batch the series holding the clicked file is put in the active pane at that image;
  the request is dropped once scanning ends.
- **Time line** (`app/nav.rs`, default view of the left panel): every study of every "patient" in one list,
  newest first (date, then time), grouped by year, with the interval to the study above. Everything opened is
  treated as one person (hospitals give different patient IDs). A red warning when names or birth dates differ,
  yellow when only IDs differ; the hover lists them. Hospital = InstitutionName (0008,0080), now kept on `Study`
  (first non-empty value); each hospital gets a colour from a fixed 8-colour list in order of first appearance.
  Filters: hospital, modality. Only the newest study and the one on screen start expanded. Series right-click
  "옆 칸에 열기" puts the series in the other pane (1×2 when the layout has one pane) for date comparison.
- **Version**: window title "DICOM 뷰어 x.y.z". `build.rs` now also embeds the icon and VERSIONINFO with the
  Windows SDK `rc.exe` on the MSVC toolchain (before, only windres on GNU), so Explorer › Properties shows it.

## CT Spine tab: cancellous bone HU, fracture / fixation risk (round 28, 1.13.0)

- **Tab** "CT Spine" (`RibbonTab::SpineHu`, stored as 13), right of CT Brain. Reuses the Fracture tab's spine
  detection (`spine::analyze`, the same job and `SpineRun`, so running either tab fills both). New: `bonehu.rs`
  (rules) and `app/spinehu.rs` (UI). `SpineRun` now also keeps `post`/`lat`, `bone: Vec<VertHu>`, the contrast
  agent ((0018,0010) or a contrast word in the series name, unless the series says PRE / non / NCE / plain) and
  kVp (0018,0060).
- **ROI** per body: ellipse on the axial slices at 30 / 50 / 70 % between the endplates (middle height column),
  semi-axes 0.68 × half the depth (walls from the reformat) and 0.68 × half the width (walked out on the mid
  slice until 2 steps below (body HU + 30)/2, ≥ 60), centred 45 % back from the front wall (keeps the
  basivertebral plexus out). Voxels > 600 HU (sclerosis / cement / metal) and < −200 HU (gas) are left out and
  counted. Mean < 0 HU → not bone (sacrum, miss) → no value. ⚠ = < 40 voxels or the three slices differ by more
  than max(50 HU, 25 %).
- **Zones** (`bonehu::ZONES`, L1, non-contrast, 120 kVp): < 50 very high fracture risk, < 90 high (Graffy 2017
  AJR, Lee 2018 JBMR), ≤ 110 osteoporosis (Pickhardt 2013, 91 % specific), < 160 osteopenia (≤ 160 90 %
  sensitive), ≥ 160 normal likely. Level-specific osteoporosis cut (Zou 2019): L1 110, L2 100, L3 85, L4 80.
  Contrast: optional −11 HU (Pickhardt 2016). Heat colours (`heat_rgb`) have stops on the zone limits.
- **Surgery** (`SURG_FLAGS`): PJK/PJF UIV < 120 (Yao 2021, Mikula 2021 122, Yoshie 2023 PMC10305565 UIV 122.8 /
  UIV+1 114.9, < 110 → defer surgery for anabolic treatment); cage subsidence < 135 (Mi 2017 132, Xi 2020 135,
  Ran 2022 115–125); pedicle screw loosening < 110 (Zou 2020, Bredow 2016 group means). UIV picker in the panel.
- **Display**: summary card (L1 when the levels are named, else the lowest reliable body) with a large gauge;
  curved sagittal with the cancellous heat map (3×3 mean of the 6 mm slab) and level / HU labels; table with a
  mini gauge per level; on the axial panes the heat map inside the body (2 mm in from the cortex, 3×3 mean of
  the full-resolution pixels, drawn as a mesh so rotation / flips follow), the ROI (solid on the measured slices)
  and a small gauge at the bottom centre.
- Curved reformats ("CURVED" / "CPR" in the series name) are refused: their slices are not one stack.
- Check: `DV_TEST_SERIES=... DV_TEST_SPINE_TOP=T7 DV_TEST_SPINE_SEL=12 DV_TEST_SPINE_UIV=10 dicom-viewer <folder>
  --test-spinehu --screenshot out.png` (prints each body's HU). On a 100 kVp abdomen CT (PRE phase, 56 y M):
  15 bodies 251–359 HU, all "normal"; the last (sacral) body is dropped as not bone.

## CT Bone tab: cancellous heat map on every CT image, any plane (round 29, 1.14.0)

- **Renamed** "CT Spine" → "CT Bone" (still `RibbonTab::SpineHu`, stored as 13; `--tab bone` or `--tab spinehu`).
  The vertebral analysis (gauge, curved sagittal, table, UIV) is unchanged; the run starts by itself on entering
  the tab only when the active pane is an axial, non-curved series.
- **Heat map** (`bonemap.rs`, rules only): every CT pane, any plane, each image read on its own (no volume, no
  reformat), cached per image (`SpineHuState::cache`, ≤ 48), one texture per pane. Steps: cortex ≥ 200 HU
  (osteoporotic endplates on a 2 mm-slice reformat are 210–250 HU), closed 1.5 mm; insides = holes of that mask
  plus points where ≥ 13 of 16 rays (≤ 40 mm, 1.5 mm grid) hit cortex and ≥ 75 % of the hits are one bone
  (bones told apart on the cortex closed with 2 mm, pieces < 5 mm² passed through) — needed because the
  basivertebral foramen leaves the axial ring of a body open. Dropped insides: gas > 30 %, median < 0 HU (fatty
  marrow, sacral canal), inscribed radius > 35 mm, > 6 cm² and > 60 % in 10–55 HU (brain), a band < 3 mm wide and
  over 8× as long (narrow disc / joint), median < 40 HU with walls > 5 mm (spinal canal, skull). A bone piece is
  kept when its rim (outer 1.5 mm) is ≥ 20 HU above the median of its inside (a contrast vessel has a darker rim).
  Coloured: ≥ 2 mm in from the bone's edge, not next to a pixel ≥ 800 HU, local mean (~1.5 mm, ≥ 3×3) in
  −200…600 HU, same `heat_rgb` colours. Each bone ≥ 150 mm² gets its mean (core ≥ 4 mm in when that is ≥ 30 % of
  it); hover gives the pixel and bone values. On the axial slices of the analysed spine series the body's ROI and
  label are drawn as before (its own generic label is left out).
- Speed (512 × 512, 0.27 mm): ~50 ms an image; 512 × 1031 reformat ~120 ms.
- Known misses: a narrow degenerated disc whose endplates touch is painted; bones whose cortex breaks into many
  pieces (dense, patchy bodies on an oblique reformat) are painted only in part; a calcified vessel ring with
  plain blood inside can be painted.
- Check: `cargo test bonemap` (synthetic ring); real cuts: `DV_BONE_RAW=<f32 HU file> DV_BONE_W=<width>
  DV_BONE_SP=<mm> cargo test --release raw_cut -- --ignored --nocapture` writes `<file>.ppm`.

## CT Bone tab: reader-chosen points and Bone ROIs, evidence gauge, .BoneQuality files (round 30, 1.15.0)

- **No automatic vertebra recognition in CT Bone.** The spine run, curved sagittal strip, level table and UIV
  picker are gone from the tab; `bonehu::measure` / `VertHu` / `SURG_FLAGS` and the extra `SpineRun` fields
  (post, lat, bone, contrast, kVp) are removed, so the Fracture tab is back to its own work. The per-image
  heat map (`bonemap.rs`) stays, behind its checkbox. Contrast correction (−11 HU) is now a checkbox only.
- **Pointer**: on every CT pane while the tab is open, the mean HU in a 1.5 mm-radius circle under the mouse,
  drawn as a circle plus a box (HU, risk words, zone; a warning when the point is outside the heat map's bone),
  also in the panel card, the ribbon gauge and the pane gauge. `risk_words`: very high / high / high
  (osteoporosis range) / intermediate (osteopenia) / low.
- **Evidence gauge** (panel): zones, every `bonehu::EVIDENCE` cut-off as a numbered tick (blue = surgery:
  screw 110, PJK 114.9 / 120, cage 132–135), ROI pins with their panel numbers, the pointer; under it the
  numbered list (HU, meaning, source); rows whose cut-off the pointer value is at or below are bright.
- **Bone ROIs** (`Role::Bone`, appended as role 9 in `rois.ron`): freehand or ellipse from the ribbon or panel,
  partial erase and undo as elsewhere. Value = mean ± SD of the ROI pixels with > 600 HU and < −200 HU left out
  and counted, cached per annotation revision. Panel list in an order the reader sets (▲ ▼), a label each
  (default "ROI n"), value, mini gauge, risk words, show (go to the image), delete. On the image each ROI is
  captioned with its label, HU and risk words. Labels and order live in `SpineHuState` (per session) and in
  .BoneQuality files.
- **.BoneQuality** (`app/bonefile.rs`, JSON): format, version, app version, UTC time, contrast / heat-map
  switches, the cut (file, frame, image number, series title, window, zoom, pan, rotation, flips, invert),
  every Bone ROI in order (label, file, frame, shape as in `rois.ron`, HU mean / SD, pixels, area, risk words at
  saving) and the DICOM files of the cut and the ROI images embedded in base64 (≤ 40 MB each). Opening (ribbon /
  panel button, file dialog, drag-and-drop, command line — `open_paths` routes the extension): original files
  when present (the folder is read, so the whole series scrolls), else the embedded copies written to
  `%LOCALAPPDATA%\DicomViewer\BoneQuality\<name>-<time>\`; Bone ROIs already on those images are replaced;
  the cut is shown and its view put back once the series is in (`bq_step`).
- Check: `DV_TEST_BONE_INDEX=1 DV_TEST_BONE_ROIS="0.42,0.40,0.52,0.50;0.53,0.42,0.60,0.50"
  DV_TEST_BONE_POINTER=0.38,0.47 DV_TEST_BQ_OUT=out.BoneQuality dicom-viewer <folder> --test-spinehu --tab bone
  --screenshot a.png` (prints each ROI), then `dicom-viewer out.BoneQuality --screenshot b.png`. On the 2019
  L-spine CT (image 1): ROI A 149 ± 34 HU (osteopenia), B 163 ± 38 HU; a file whose paths were broken reopened
  from the embedded copy with the zoom and the ROI order restored. `cargo test` includes a base64 round trip.


## Study list modes, time line view, Cobb angle, study search, several discs at once, ECG waveforms (round 31, 1.17.0)

- **List modes** (`app/nav.rs`): 날짜순 (studies by date, newest first, by year), 병원별 (one block per hospital,
  each with its own background colour from a fixed list, studies by date inside), 환자별 (patient → studies).
  Order: newest / oldest first or 직접 (custom order kept in `nav.custom` by study UID; ▲ ▼ on each study or
  its right-click menu). Hospital filter as before. The modality filter of round 27 is replaced by the search.
- **Time line** (`app/timeline.rs`, Ctrl+T or the ribbon/list button): one row per hospital, one column per date,
  a card per study (date, description, modality chips, up to 4 thumbnails, series and image count). Clicking a card
  opens its first series in the active pane and goes back to the images (the list scrolls to and opens that study);
  clicking a thumbnail opens that series. Esc or [◀ 영상으로 돌아가기] goes back.
- **Cobb angle** (`annot.rs`, tool C, Measure ribbon): drag a line along the upper end vertebra's endplate, then a
  second along the lower one (Esc cancels). `cobb_deg` takes both directions pointing right (so the order the ends
  were drawn in does not matter) and gives 0–180° with pixel spacing applied. A faint dashed construction shows
  which angle was measured: if the lines (extended) meet near the image, the extensions to the crossing and an arc
  between them; otherwise perpendiculars from the line midpoints with right-angle marks and the arc where they
  cross; the label ("Cobb 38.5°") sits on the arc's bisector. Saved in `rois.ron` as `SShape::Cobb([f32; 8])`.
- **Search** (`study_search.rs` rules, `app/search.rs` UI): a box and keyword buttons above the list (and a wider
  row on the time line). 16 keywords in two groups — kind (MRI, CT, X-ray, 초음파, EKG, 유방촬영, 혈관조영,
  PET·핵의학, 골밀도) and part (흉부, 뇌·머리, 척추, 복부, 골반·고관절, 팔다리, 심장) — each matched on modality,
  Body Part Examined and whole words in the study / series descriptions; typed words map to keywords through
  aliases in Korean and English (cxr → X-ray + 흉부, 심초음파 → 초음파 + 심장, "흉부ct" is split), other words
  match the hospital, date (2023, 2023-05), description, patient, disc label. Within a group: OR; across groups
  and words: AND; the series found are the intersection per series. Buttons show how many studies each finds.
  Results: the list and time line show only matching studies, matching series marked yellow and opened; when the
  query rests 0.6 s and the active pane is not a result, the newest result opens. F3 / Shift+F3 (◀ ▶) go through
  the results in time order (the yellow bar above the panes says which, "결과 i/n"); [⊞ 4건 나란히] opens up to
  four results ending at the current one in 1×2 / 2×2, oldest top left. Hits are cached per (query, library
  generation) and recomputed at most ~3×/s while discs are still being read.
- **Several discs at once** (`library.rs` `ScanJob` / `Source` / `run_job`, `drives.rs`, `app/discs.rs`): each disc
  or folder is a source with its own thread pool (2 readers per CD·DVD, ≤3 per USB, 4 per network share, local
  disks share the cores), its own progress (listing → reading → done / stopped), ✖ to stop it, and a row at the top
  of the list. [💿 CD·DVD] lists drives with media (`GetLogicalDrives` / `GetDriveTypeW` /
  `GetVolumeInformationW`, error dialogs off), earlier copies and added folders. Default: each file is copied to
  `%LOCALAPPDATA%\DicomViewer\discs\<label>_<serial>\` (`.part` then rename, equal size skipped) and the copy is
  indexed, so discs can be swapped and the same disc reopens from its copy. Every disc read is watched (volume
  serial, 1 s): when it is taken out, items read straight from it (all of them without copying, else only the files
  that failed to copy) leave the list, the panes showing them are emptied and every decoded image and thumbnail is
  dropped, so another disc's files at the same paths are never shown under the old study; read again, they return.
  Files already read (hashed path set) are skipped when a disc or folder is read again.
- **Memory on slow PCs**: indexing reads headers only (stop before pixels); an image is a few hundred bytes in the
  list (`frame_of_ref` shared per series as `Arc<str>`, paths shrunk), problems are capped at 20 000 (count of the
  rest kept, the panel lays out only the rows on screen). Decoded-image cache = RAM/8 within 160 MB – 1.4 GB;
  every 2 s `Decoder::adapt` shrinks it while Windows has < 10 % memory free and restores it above 20 % (status-bar
  hover shows the limit). Thumbnails are asked for only by cards on screen, and a decode > 4 MB made only for a
  thumbnail is released at once. Reader threads run at below-normal priority; the list is re-sorted incrementally.
- **ECG** (`ecg.rs`): DICOM Waveform objects (12-lead, general ECG …; SOP class 1.2.840.10008.5.1.4.1.1.9.*) used
  to be dropped. The rhythm group (else the largest) is read (8/16/32-bit, sensitivity, correction, baseline,
  units), lead names normalised ("Lead I (Einthoven)" → I), III / aVR / aVL / aVF derived from I and II when
  missing, and drawn on ECG paper as an RGB image: 25 mm/s, 10 mm/mV, 1 / 5 mm grid, 1 mV calibration pulse,
  3 × 4 layout of 2.5 s plus a 10 s II rhythm strip (other records: one row per channel, ≤ 24, first 10 s).
  Series description falls back to "심전도 12유도" / "심전도 n채널"; EKG search finds them by modality ECG.
- Checks: `cargo test` (study_search keywords and aliases, ecg leads and drawing, drives names and copying,
  `library::disc_copied_while_read`: copy, re-read skip, disc taken out with and without copying, Cobb values).
  Screens: `DV_TEST_NAV=<tokens> dicom-viewer <folders…> --screenshot out.png` with tokens date | site | patient |
  old | timeline | move | click<n> | q:<words> | k:<button> | f3x<n> | sbs | discs | sources;
  `DV_TEST_COBB="x1,y1,x2,y2;x3,y3,x4,y4|…"` (fractions of the image) adds Cobb measurements to pane 1.

## .newdicom save format, Shift snapping, zoom-to-cursor, licence and embedded authorship (round 32, 1.18.0)

- **.newdicom** (`app/newdoc.rs`): a ZIP container that saves a whole image series with everything
  drawn on it (any modality), chosen because a ZIP is extensible (unknown entries are ignored by
  old readers), lets the entry list and `manifest.json` be read without loading the images (central
  directory at the end), and decompresses each entry on demand. Layout: `manifest.json` (format,
  version, app version, author/copyright/notice, `nifti::Source` patient/study/series, view,
  the image list, and every annotation as `roi_file::SShape`+`STag` with role and length/area),
  `images/NNNN_name` (the original DICOM files in display order, Deflated), `preview.png` (a 256-px
  thumbnail of the shown image). Save: `newdoc_save(vi, path)` collects the unique source files of
  `v.stack` in order, reads their bytes, serialises all annotations on every (file, frame), writes
  atomically via a `.part` rename. Open (`newdoc_load`, routed in `open_paths` like `.BoneQuality`):
  reads the manifest, extracts the images to `%LOCALAPPDATA%\DicomViewer\newdicom\<stem>-<utc>\`,
  re-adds the annotations (skipping duplicates by serialised-shape equality), scans that folder as
  an ordinary series, and `newdoc_step` restores the saved image index and view (wl/zoom/pan/
  rotate/flips/invert) once it is on screen. Ribbon 저장 group + file menu (save/open); installer
  registers `.newdicom` as the program's own double-click format. Uses the `zip` crate (deflate
  only). Tests: `newdoc::archive_round_trip_and_peek` (write → read manifest without extracting,
  list names, read one image entry alone) and `rejects_other_zip`; the checks hook
  `DV_TEST_NEWDOC_OUT=path` saves pane 1, verified by a save+reopen screenshot (Cobb measurement
  returns on the extracted MR series).
- **Shift while drawing** (`annot::snap_line` / `snap_square`, applied in `app.rs` during drag and
  on the angle's third point): lines, angle arms, Cobb lines and arrows snap to horizontal or
  vertical (whichever is nearer, `|dx|>=|dy|`); boxes snap to a square and ellipses to a circle
  sized by the larger side, on the pointer's side. Images are shown with square pixels and only
  quarter-turn rotation, so this is horizontal/vertical on screen. Test `annot::shift_snaps`.
- **Zoom to the cursor** (`ViewerApp::zoom_about`): the Zoom tool drag and Ctrl+wheel/pinch now keep
  the image point under the mouse fixed (`c1 = at + (c0-at)*(z/z0)`, pan adjusted), instead of
  scaling about the pane centre — the drag uses the press origin, the wheel the hover position.
- **Licence and embedded authorship** (`src/license.rs`, `LICENSE.txt` at repo root): proprietary
  freeware, author 윤선진 (Seon-Jin Yoon), source closed, modification and reverse engineering
  prohibited. `LICENSE.txt` is embedded with `include_str!` and shown in the ⓒ 라이선스 window
  (ribbon 보기 group); `license::seal()` references the banner and writes an authorship line to the
  audit log at start-up so the strings stay in the binary. `build.rs` adds `CompanyName`,
  `LegalCopyright` and `LegalTrademarks` to the EXE's version resource (also fixes the NSIS
  LegalCopyright warning); the installer shows LICENSE.txt on an agreement page with a checkbox,
  bundles it, and sets its own version keys. Note: client-side anti-reversing cannot stop a
  determined decompiler on a native binary; the real protection is the private source (symbols are
  stripped) plus these legal notices. `panic = "abort"` was deliberately **not** used, because
  `library::run_job` relies on `catch_unwind` to survive corrupt DICOM files.

## Renamed to Dicomcraft-neurospine; honest AI/open-source attribution; PACSPLUS button removed (round 33, 1.18.0)

- **Product name** is now **Dicomcraft-neurospine** (`license::APP_NAME`), shown in the window title
  (`main.rs`), the ⓒ licence window and problem-report header (`app.rs`), the EXE version resource
  (`build.rs` ProductName/FileDescription), and the installer (NSIS `APPNAME`, product/file-
  description keys, right-click menu labels, and the setup filename `Dicomcraft-neurospine-Setup-
  <ver>.exe` in `build-installer.ps1`). Internal identifiers are kept for compatibility so existing
  users keep their data: the executable is still `dicom-viewer.exe`, the data folder is still
  `%LOCALAPPDATA%\DicomViewer`, and the registry key/uninstall entry is still `DicomViewer`.
- **Honest attribution** (`license::MADE_WITH`, LICENSE.txt, notice-ko.txt, README-ko.txt, the ⓒ
  licence window): states that Seon-Jin Yoon built the software by running AI (LLMs) to combine and
  build upon open-source components, whose licences are in THIRD-PARTY.txt.
- **PACSPLUS** quick-open button and file-menu entry removed (ribbon 열기 group / file menu), and the
  `pacsplus_image_dir` helper (which read `C:\PACSPLUS\PPW 5.1\PacsPlus.ini`) deleted.

## Policy change: source-available (public) instead of closed (round 34, 1.18.0)

- The project is now published publicly (source-available), so the licence was made consistent:
  `LICENSE.txt` clause 2 is "source-available, not open source" and clause 3 restricts modification,
  derivative works and redistribution (reverse-engineering is no longer restricted, since the source
  is public). The same wording was updated in `license::BANNER`, the ⓒ licence window intro
  (`app.rs`), the EXE version resource (`build.rs` LegalTrademarks/Comments), `notice-ko.txt` and
  `README-ko.txt`. Copyright is still reserved by Seon-Jin Yoon; it remains freeware; the honest
  AI/open-source attribution (`license::MADE_WITH`) is unchanged.

## In-app update (GitHub Releases) and optional code signing (round 35, 1.19.0)

- **Update check** (`app/update.rs`): on start-up (persisted `update_auto`, default on; off in demo/
  screenshot runs) and via 도움말 > 🔄 업데이트, the app GETs the latest GitHub Release of
  `hospital-better/dicomcraft-neurospine`, compares `tag_name` with `CARGO_PKG_VERSION` (numeric,
  leading `v` ignored), and if newer shows the version, size, release notes and [지금 업데이트].
  Clicking downloads the `*Setup*.exe` asset, verifies SHA-256 against the `*.sha256.txt` asset (if
  present), then `ShellExecuteW`s the installer (UAC via its manifest) and exits. No HTTP crate: the
  request and download run through Windows' built-in `curl.exe` (Schannel), the hash through
  `certutil`; a generic User-Agent and no patient/user data are sent. A missing release (404) is
  treated as "up to date". Checks run in background threads via an mpsc channel drained in
  `update_poll`. Test `update::tests::version_compare`; preview hook `DV_TEST_UPDATE=1`.
- **Code signing** (`installer/build-installer.ps1`): optional Authenticode signing of both exes and
  the installer with `signtool` (`/fd SHA256 /tr <ts> /td SHA256`), configured by env
  (`DV_SIGN_PFX`+`DV_SIGN_PASS`, or `DV_SIGN_SHA1` thumbprint, or `DV_SIGN_ARGS` for Azure Trusted
  Signing; `DV_SIGN_TS` timestamp URL, `DV_SIGNTOOL` path). No-op when unset. A valid signature
  removes the SmartScreen "unknown publisher" warning on both the installer and auto-updates.
