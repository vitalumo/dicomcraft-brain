# What we found in C:\PACSPLUS\PPW 5.1\PacsPlusDV.exe

PacsPlusDV.exe is a program for Windows, built for x86 (32-bit). Its internal names were removed (stripped), so most functions will have generated names.

Evidence ev_389b7be01d016d96006f2e40bab64d7dbcba003c7decb2af749d0a5799b44b49.

```json
{
  "architecture": "x86",
  "bits": 32,
  "dotnet_arch": null,
  "entry_point": "0x606c4a",
  "format": "pe",
  "format_name": "PE (Windows)",
  "kind": "executable",
  "libraries": [
    "ADVAPI32.dll",
    "COMCTL32.dll",
    "COMDLG32.dll",
    "GDI32.dll",
    "IPHLPAPI.DLL",
    "IdleTrac.dll",
    "KERNEL32.dll",
    "Ltdic15u.dll",
    "Ltwvc15u.dll",
    "MSVCP90.dll",
    "MSVCR90.dll",
    "OLEAUT32.dll",
    "PPBIU.dll",
    "PPCFU.dll",
    "PPCoreU.dll",
    "PPDCMU.dll",
    "PPDEMOU.dll",
    "PPDbSvrCfgU.dll",
    "PPFMXTemplateDataU.dll",
    "PPIPFU.dll",
    "PPLMClient3U.dll",
    "PPOPTBKUPU.dll",
    "PPPRTU.DLL",
    "PPPSCUU.dll",
    "PPQRSCUU.dll",
    "PPSSCPU.dll",
    "PPSSCUU.dll",
    "PPSVIEWU.dll",
    "PPStitchU.dll",
    "PPTHMU.dll",
    "PPVoiceAudioU.dll",
    "PSAPI.DLL"
  ],
  "next_steps": [
    {
      "tool": "core_overview_show",
      "why": "a one-page summary: sections, imports, counts"
    },
    {
      "tool": "native_functions_list",
      "why": "every function we found"
    },
    {
      "tool": "native_strings_find",
      "why": "find text the program shows or uses"
    },
    {
      "tool": "native_function_study",
      "why": "a full dossier on one function (start with main or the entry point)"
    },
    {
      "tool": "core_feature_find",
      "why": "follow a word you see in the app to the code behind it"
    },
    {
      "tool": "native_pe_resources_list",
      "why": "icons, version information and the manifest"
    }
  ],
  "operating_system": "Windows",
  "plain_english": "PacsPlusDV.exe is a program for Windows, built for x86 (32-bit). Its internal names were removed (stripped), so most functions will have generated names.",
  "recommended_toolsets": [
    "core",
    "native",
    "formats"
  ],
  "stripped": true,
  "symbol_table_stripped": true,
  "toolchain_hints": [
    {
      "category": "compiler",
      "evidence": "Rich header",
      "id": "msvc",
      "label": "Microsoft Visual C++ toolchain",
      "strength": "strong"
    }
  ]
}
```

## Ghidra

Deep mode: Ghidra has analysed C:\PACSPLUS\PPW 5.1\PacsPlusDV.exe (8 min), so decompiling it is quick.
