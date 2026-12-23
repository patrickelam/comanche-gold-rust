# Orientation - WC3.EXE (CD version, VER=3.51.11)

Source: oracle string-table review. Binary is md5
`d4229916544ebea014b7c6ef86adafc0`, 945,152 bytes.

## Subsystem architecture

The engine is organized into named managers, each with a distinct error-string
prefix. These are the primary anchors for function naming - a function
referencing a `XXXMGR:` string almost certainly belongs to that subsystem.

| Prefix | Subsystem | Notes |
|---|---|---|
| `MEMMGR` | memory manager | pointer table, swapfile, fragmentation stats, `SYSDUMP.TXT` output |
| `FILEMGR` / `pffmgr` | file / PFF archive layer | `PFF HEADERS`, `PFF STRUCT`, `file_Create`, `file_RawOpenEx`, `file_FileSizeEx`, `file_RawLoaderEx` |
| `DRVMGR` / `SYSMGR` | driver / system layer | driver load/uninit, `sys_DumpException` |
| `AUDIOMGR` | sound | DirectSound errors; `.kda` and `.wav` asset names |
| `ANIMMGR` | KDV cinematics | KDV validation/playback |
| `TRIGMGR` | mission triggers | `Over Max Trigger Memory`, `Bad Trigger`, `Operator Overstack - Line #` (stack-machine evaluation of trigger conditions?) |
| `MISMGR` / `MISSION` | mission scripting | parse errors w/ line numbers, AI plot/move routine dispatch |
| `POLYMGR` | 3D objects | textures, frames, attachment points; `.3do` files (`flare.3do`) |
| `PALMGR` | palettes | color range management, auto-image palettes |
| `FONTMGR` / `MENUMGR` | fonts / menus | `.FNT` files (helv*, HUD*), `WC3.MNU` |

## Multiplayer / NovaWorld

- Hardcoded IP `204.242.172.221` - almost certainly the original NovaWorld
  master/lobby server
- Lobby/session key-value vocabulary in plaintext:
  `MP= MPT= HIP= UI= GI= ST= MSN= MIP= ML= SL= SK=` + `MaxPlayers= SkillLevel= MissionName= SessionId= GameName=`
  - this is the wire-format grammar for the lobby layer (compare NovaResearch
  GLB/GSB docs)
- `update.exe %lu` - autoupdate mechanism
- `Nolist CGSTATD ... Comanche Gold Novaworld` - server-list related strings
- Player table format strings (10 player slots shown; native co-op is 4)

## Crash analysis hooks

- `sys_DumpException` writes full context dumps: EIP/ESP/EBP/ESI/EDI/ECX/EDX/
  EAX/EBX + stack + "Adjusted EIP" to a file. Crash repro on Windows should
  hand us faulting addresses directly - check install dir for dump files
  after a crash
- `MEMMGR` corruption errors (`Memory Pointer corrupted`, `Last Memory
  Pointer: ####h`, `Calling Sub-Routine: ####h`) also self-report

## Cheats (documented in binary)

`pigsoink` (max overkill), `imacow`/`ubbercow`/`bbercow` (freeze time),
`imarat`/`ubberrat`/`bberrat` (invisible), `harmony` (GPS hellfires),
`mercenary`, `loadme` (reload), plus `die wingman!`/`die team mate!` -
implies wingman/teammate state management. Cheat parser is a useful
small subsystem for early differential testing.

## Structural notes

- Assets are referenced as bare filenames (`CGOLD.PFF`, `WC3.MNU`,
  `C1M1_PAL.PCX`, `flare.3do`) - everything virtualized through the PFF
  layer; `pffmgr` is the central I/O bottleneck to characterize first
- `D:\C3G\*.PFF` strings suggest dev-time CD path fallback or CD check logic
- `DEMO.REC` + `Corrupted Demo File` - built-in demo record/playback; highly
  relevant for golden-master input replay design
- `IFL file error` in CMDMGR - IFL = image file list? (anim frame lists)
- `WSETUP.CFG`, `NW.CFG`, `SETUP.CD`, `C3.SAV`, `C3.NAM` - config/save files
- KDV cinematics: `h_msm h_air h_sls h_dsc h_cam h_kyr h_mon h_sak h_ind`
  (intro videos per theater?), `HINTRO.KDV`, `HOVRVIEW.KDV`
