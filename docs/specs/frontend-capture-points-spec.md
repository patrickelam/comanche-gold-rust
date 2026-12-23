# Oracle frontend capture points

How to capture oracle framebuffer truth for the frontend - main menu,
campaign select, preflight briefing/map/loadout, credits, line editor - as
opposed to the in-mission capture hooked at the camera-render RET
(`0x004B46F4`). All capture addresses below are byte-verified against the
canonical retail executable's machine code.

## 1. Capture points

### Primary frontend/menu hook: entry of `0x00458bda` [BYTES]

`FUN_00458bda` is the menu background-restore routine. Its entire body:

```text
0x00458bda  mov edi, [0x451888]     ; logical framebuffer
0x00458be0  mov esi, [0x451884]     ; aux/screen-save buffer
0x00458be6  cld
0x00458be7  mov ecx, [0x451898]     ; framebuffer byte size
0x00458bed  shr ecx, 2
0x00458bf0  rep movsd
0x00458bf2  ret
```

The menu render/present sequence in `FUN_00458c7a` is: render menu → present
→ call `FUN_00458bda` to restore the saved background. Therefore **at entry
to `00458bda` the logical framebuffer still contains the complete presented
menu frame**, and the restore has not yet run. Hook the entry, never the
RET of `FUN_00458c7a` - by then the menu pixels are gone.

`FUN_00458911` performs an initial redraw before waiting for input, so even
the first frame of a freshly entered menu is captured. `FUN_00458bf3`
(screen save) copies the framebuffer into `DAT_00451884` before the menu
draws - which is why the restore can copy it back.

`00458bda` is also called by the text line editor `004c0fa6` - still a
frontend visual state and normally desirable to capture.

Caveat: if `DAT_00458898 != 0` - a byte flag, read it as a byte, not a dword -
`FUN_00458c7a` uses a non-restoring path and
never calls `00458bda`. Normal reset-driven frontend menus use the zero
path; in-mission menu-bar contexts may not. For those use the global
fallback (below).

### Primary preflight hook: entry of `0x004b8850` [BYTES]

`FUN_004b8850` is the preflight cursor-underlay restore. Its entry:

```text
0x004b8850  cmp dword ptr [0x4c21ec], 0
0x004b8857  jne 0x4b8896            ; skip when cursor not composited
0x004b8859  mov esi, 0x4b9ca0       ; saved-underlay record stream
            ... replays saved pixels back into the framebuffer ...
```

The preflight modal loop (`LAB_004bcb1d` in `004bc380`) each iteration:
invokes the active redraw callback (`PTR_FUN_004bc2a8`), waits for the timer,
hit-tests the mouse, composites the cursor (`FUN_004b86c0` writing directly
into `fb + y*pitch + x`), presents (`FUN_00451905`), then calls
`FUN_004b8850`. Therefore entry to `004b8850` captures the exact presented
frame **including the software cursor**, before the cursor is removed.

Optional cursorless variant: hook entry of `FUN_004b86c0` (`0x004b86c0`) -
the page is complete but the cursor compositor has not yet written the
sprite. Useful when goldens should exclude the mouse.

Expect duplicate hits in preflight: both the redraw callback and the outer
modal loop can present in one iteration. Deduplicate by framebuffer hash or
capture only the first hit after a page-transition input.

### Global fallback/diagnostic hook: entry of `0x00451905` [BYTES]

`FUN_00451905` is the common logical-frame present entry:

```text
0x00451905  call 0x4518a9
0x0045190a  cmp dword ptr [0x4e9348], 0
0x00451911  je 0x45192a
0x00451913  mov esi, [0x451888]
0x00451919  call 0x4d6760
0x0045191e  mov esi, [0x451888]
0x00451924  call 0x4d6780
0x00451929  ret
0x0045192a  mov esi, [0x451888]
0x00451930  call 0x4d6750
0x00451935  ret
```

Used by menu redraw, preflight, transitions, line editor, credits, mission
loading, and more. Use only with filtering (by return address or phase). It
is the correct fallback for `DAT_00458898 != 0` menu paths, credits, and
transition/loading screens. Do not use unfiltered as a primary hook unless
capturing every presented frame is acceptable.

### Not suitable

- `0x004B46F4` (mission camera-render RET) does not run in the frontend.
- End of `FUN_00458c7a` is too late - the background restore has already run.

## 2. Framebuffer and palette layout

Same MEMMGR logical backbuffer as mission capture:

| address | meaning |
|---:|---|
| `0x00451884` | aux/screen-save buffer pointer (NOT depth in frontend) |
| `0x00451888` | logical framebuffer pointer |
| `0x0045188C` | pitch |
| `0x00451890` | height |
| `0x00451894` | alternate stride/aspect value |
| `0x00451898` | framebuffer byte size |
| `0x004E747C` | physical/mode width |
| `0x004E7480` | physical/mode height |
| `0x004E8E94` | bytes-per-pixel factor (1 in normal gameplay - 8bpp) |
| `0x004D0AD0` | canonical working palette, 768 bytes RGB |
| `0x004D07D0` | master/source palette, 768 bytes RGB |
| `0x004E8F40` | hardware palette table A, 1024 bytes |
| `0x004E8A68` | hardware palette table B, 1024 bytes |

`FUN_004519dd` copies mode width into pitch and height, computes
`size = width*height*bpp_factor`, allocates the framebuffer. Pixel addressing
is `fb + y*pitch + x`. Aux allocation is `2*fb_size + 0x10`.

In the frontend `DAT_00451884` is a screen-save buffer, not depth. Frontend
captures must omit `.depth.bin` or name it `.aux.bin`; the buffer must not be
interpreted as z-depth.

`.palette.bin` is the 768-byte working palette at `0x004D0AD0`, matching
mission capture tooling. Master palette and hardware tables are optional
diagnostics.

## 3. Resolution behavior

Menus are **not inherently fixed at 320×200** in the oracle.
`FUN_004c0302` reads the configured video-mode byte `DAT_00412645`;
`FUN_004c2262` looks up width/height in the nine-entry mode table and passes
those dimensions with bit depth 8; `FUN_004519dd` reallocates the logical
framebuffer at those dimensions. Menu artwork is scaled/copied to the active
resolution in `004c0b43` (menu-flow-spec). Font resolution class depends on
mode width (`004c1bbb`).

**The capture tool must read pitch/height/size freshly at every hit.** Never
assume 320×200 or 640×480.

## 4. Input injection

### Keyboard queue

| address | meaning |
|---:|---|
| `0x004C23A0` | 128-byte key-state base, indexed by scan code |
| `0x004C2420` | key press/repeat count base |
| `0x004C2520` | 32-entry dword key queue |
| `0x004C25A0` | queue count |
| `0x004C25A4` | repeat suppression flag |

`input_key_down_enqueue` `004c261a` appends queue dwords formatted
`((modifier_bits << 8) | scan) << 16` - for unmodified keys simply
`scan << 16` - while count `< 0x20`, then sets bit 0 of the key-state byte.
`input_key_dequeue` pops entry zero, decrements count, memmoves down.

Direct debugger injection recipe:

1. Stop at a capture breakpoint (process paused).
2. Optionally increment `DAT_004c2420 + scan`.
3. Set `DAT_004c23a0 + scan` bit 0.
4. Write `scan << 16` to `DAT_004c2520 + 4*count`.
5. Write `count + 1` to `DAT_004c25a0` **last**.
6. After the key is consumed, clear bit 0 in key-state if held/repeat
   behavior matters.

Setting the key-state byte is required for preflight:
`loadout_input_dispatch` `004bd1b0` requires both a queued scan byte and a
nonzero key-state byte.

OS-level scan-code injection is the safer black-box method and the existing
harness uses it (maintainer capture tooling, not part of this repository); direct queue injection is
more deterministic when the debugger is already paused at a capture point.

### Useful scan bytes

| action | scan |
|---|---:|
| Escape/back | `0x01` |
| Enter/accept | `0x1c` |
| Space/accept, skip cinematics | `0x39` |
| up (unextended) | `0x48` |
| down (unextended) | `0x50` |
| left (unextended) | `0x4b` |
| right (unextended) | `0x4d` |
| Delete/name edit | `0x53` |
| Tab | `0x0f` |

Extended navigation keys translate to virtual slots `0x74/0x76/0x71/0x79`
(left/right/up/down); the unextended forms above are accepted directly by
the menu core. Unmodified navigation needs no modifier bits.

### Mouse

Raw x/y at `_DAT_004e85c0/_DAT_004e85c4`; `ui_mouse_init` scales into logical
640×480 coordinates. Logical mouse x/y at `DAT_004b86a5`/`DAT_004b86a9`,
button state `DAT_004b86b3`. Hit rectangles are the first four dwords of
10-dword control records. Keyboard Enter is sufficient for the ordinary
briefing/map/loadout flow; mouse injection is mainly needed for ordnance +/-
experiments. Direct writes must maintain press state across at least one
modal-loop iteration then release - edge detection compares current and
prior button bytes.

## 5. Navigation state machine

### Frontend

```text
startup/intro → >NAME pilot roster → >MAIN duty roster
  → mission-family menus: MIS1/CAM1/CAM2/MISA/USER/MULT/...
  → lowercase mission token (e.g. c1m1)
  → mission_load_and_game_loop 004bf72e
  → loadout_screen_run 004bc380 for eligible single-player non-attract runs
```

Tokens: `MIS1 = 0x4d495331`, `CAM1 = 0x43414d31`, `CAM2 = 0x43414d32`,
`_ESC = 0x5f455343`, `_DEL = 0x5f44454c`, `EXIT = 0x45584954`.

Startup sequence: Space skips cinematics; Enter selects pilot; Enter
activates the default Training Flights row; scan `0x50` moves down; Enter
accepts.

### Preflight

One custom modal controller (`loadout_screen_run` `004bc380`) with
page/control-table switching - briefing pages → overview map → ordnance
loadout → mission loading/launch.

| address/value | meaning |
|---|---|
| `PTR_DAT_004b9db4` | active control-table pointer |
| `PTR_FUN_004bc2a8` | active redraw callback |
| `0x004b9db8` | root control table |
| `0x004b9efc` | map-page control table base |
| `0x004ba158` | ordnance/loadout control table [BYTES: contains ordnance increment/decrement callbacks; installed by map-accept `004bd8f1`] |
| `FUN_004bd974` / `0x004bd974` | root panel redraw |
| `FUN_004bcb8a` / `0x004bcb8a` | map/pannable waypoint redraw |
| `FUN_004bd65a` / `0x004bd65a` | loadout redraw - unlike root/map redraws it does NOT present/restore itself, so loadout's only complete presented-frame capture is the outer-modal `004b8850` hit |

### Capture-phase discrimination [BYTES]

`004b8850` is reached from multiple call sites, distinguishable by return
address:

| return address | call site |
|---|---|
| `004bcb4b` | outer modal loop restore |
| `004bcff5` | map redraw restore |
| `004bd9ec` | root redraw restore |

Keyboard dispatch happens after the outer restore. Input injected at a
redraw-callback hit means the next outer hit can still be pre-input - inject
at outer-modal hits and treat the next valid post-input frame as the capture.
For loadout (redraw `004bd65a`), outer hits are the ONLY valid frames.

### Menu accept-frame ordering [BYTES]

`00458911` sets the flash state and calls `00458c7a` before returning the
action token: the FIRST `00458bda` hit after Enter is still the OLD screen,
highlighted for acceptance - not the destination menu. Capture automation
must consume or intentionally label this accept frame.
| `DAT_004bc310` | Hellfire packed current/target counts |
| `DAT_004bc314` | Stinger counts |
| `DAT_004bc318` | rocket counts |
| `DAT_004bc31c` | EFAMS boundary/sign state |

Map-page activation (`004bda67`) installs table `004b9efc` + redraw
`004bcb8a`; root reactivation (`004bdcc7`) restores table `004b9db8` +
redraw `004bd974`. Enter is the accept/next hotkey; the hit table maps scan
`0x1c` to the lower-right accept control.

Do not assume a fixed number of Enters to reach a page: briefing text can
span multiple `|/` pages. Capture automation must classify state by
control-table/redraw pointers or image hashes rather than input count.

## 6. Timing

Multimedia timer period `0x21` = 33 ms; callback increments `DAT_004e85a0`
by 2, `DAT_004e85a8` by 4, advances `DAT_004e8590` by a fixed-point fraction.
Preflight waits for `DAT_004e8590` to advance by 4 per iteration - redraws
continuously around 30 Hz. Frontend MNU menus are event-driven: initial
redraw before input, redraw after navigation or activation. Attract-mode
threshold is `0x1c20` (7200) in `DAT_004e85a8` - roughly 59.4 seconds idle.

**Capture automation must use breakpoint hits as synchronization, not fixed
sleeps.** Timeouts indicate a missed key or unexpected screen state.

## 7. Capture metadata format

```json
{
  "format": "comanche-gold-frontend-capture-v1",
  "source": "oracle",
  "capture_point": "00458bda or 004b8850",
  "screen": "pilot_roster/duty_roster/training/briefing/map/loadout/...",
  "input_sequence": [],
  "mission_token": "c1m1",
  "geometry": {
    "framebuffer_ptr": 0, "aux_ptr": 0, "pitch": 0, "width": 0,
    "height": 0, "alt_stride": 0, "framebuffer_size": 0,
    "physical_width": 0, "physical_height": 0, "bpp_factor": 1
  },
  "menu_state": {
    "orientation_or_column": "DAT_00458896",
    "selected_row": "DAT_00458897",
    "save_restore_flag": "DAT_00458898",
    "item_count": "DAT_004135c0"
  },
  "preflight_state": {
    "control_table_ptr": 0, "redraw_callback_ptr": 0,
    "hellfire_state": 0, "stinger_state": 0,
    "rocket_state": 0, "efams_state": 0
  },
  "time": { "time_004e8590": 0, "time_004e85a0": 0, "idle_004e85a8": 0 },
  "files": {},
  "hashes": {}
}
```

Artifacts: `*.fb.bin` exactly `framebuffer_size` raw indexed pixels;
`*.palette.bin` 768 bytes from `0x004D0AD0`; optional `*.master-palette.bin`;
optional `*.diag.bin` concatenating both hardware tables. Never label the
aux buffer as depth for frontend captures.

## 8. Validated automation facts

- Menu capture automation classifies screens by the current-menu token at
  `DAT_0045886c`, not by persisted row positions. `ensure-menu-row` uses
  `DAT_00458897` to normalize rows because C3.NAM persists menu cursors.
- Live preflight control-table validation confirms root/briefing table
  `004b9db8` with redraw `004bd974`, map table `004b9efc` with redraw
  `004bcb8a`, and loadout table `004ba158` with redraw `004bd65a`.
- Cursor-including preflight captures are host-mouse-position dependent.
  Canonical repeatable goldens use the cursorless `004b86c0` hook. With that
  hook the default C1M1 navigation corpus repeats byte-exactly across all 12
  capture records, including both briefing pages, map, and loadout.
- Loadout has no redraw-callback present/restore hit because `004bd65a` does
  not present; the outer-modal restore hit is the only complete presented
  loadout frame even when using the cursorless compositor-entry hook.
