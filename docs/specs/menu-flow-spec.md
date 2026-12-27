# Menu / mission-flow systems spec - frontend, preflight, debrief, escape menu, demo replay

Oracle: WC3.EXE VER=3.51.11. Function addresses are image-base absolute
virtual addresses; data symbols use their `DAT_` names. Primary evidence:

- `menu_shell` 004be4e8 - game orchestrator / frontend dispatcher
- `mission_load_and_game_loop` 004bf72e - mission launch tail
- `in_game_escape_menu` 004b72c2 - ESC menu-bar loop and token handlers
- `FUN_00458911` - menu interaction core (keyboard input, variable writes)
- `font_escape_render` 00412985 / `font_variable_parse` 00412d16 - text DSL
- Retail `WC3.MNU` extracted from RESOURCE.PFF (12610 bytes, plaintext, no
  NoVa trailer). The circulating DC99 mod copy differs only in unlocking the
  Edit bar menu and raising detail-level ceilings - grammar identical.

## 1. Architecture

The entire frontend, the in-mission escape menu, the debrief screens, and most
in-flight text overlays are rendered and driven by ONE system: the FONTMGR/MNU
formatted-text engine. `WC3.MNU` is a plaintext menu-definition script loaded
at startup by `menu_script_load` (0045889a - loads then NoVa-decrypts, a no-op
for the plaintext retail file) and parsed by `mnu_tables_load_parse`
(004c0e20, fatal-errors with "Error: WC3.MNU corrupt, no NAME or CMAC entry").

Flow of control:

1. `menu_shell` (004be4e8) runs at program start: file check, MNU load, pilot
   roster, then the frontend dispatcher loop.
2. Menus are displayed by running the MNU interpreter (`menu_run` 004588bf /
   `menu_run_reset` 004588d2 → shell 00458911). Items carry `~TOKEN` actions;
   activation returns the 4-character token as a big-endian dword
   (`'MIS1'` = 0x4d495331, `'_ESC'` = 0x5f455343, `'_DEL'` = 0x5f44454c).
3. The dispatcher (`menu_shell` frontend loop, `in_game_escape_menu` in-mission)
   compares the token dword against its handler table and acts.
4. Mission launch copies the lowercase mission token (`c1m1`…) into the asset
   name templates `C1M1_PAL.PCX` / `1234.POS` / `1234.INF` / `1234.ORD` /
   `1234.JIM` etc. and enters `mission_load_and_game_loop` (004bf72e).

Menu chrome: three frame styles installed by function-pointer triplets
(PTR_FUN_00411e28/2c/30 = frame draw / item highlight / title-underline):

- `menu_frame_style_boxed` 00411e9d - raised-bevel panel (default; cockpit
  PANEL_OB menus) - `menu_frame_draw_boxed` 00411ec4, solid highlight
  00411fb7 (inverted flash while DAT_00413d5c nonzero), title strip 004120e2.
- `menu_frame_style_shadow` 00411e77 - translucent drop-shadow over the
  terrain (framebuffer read-modify-write through shading table, 0041215e),
  remapped highlight 0041232c, fixed underline 00412401, alt color scheme
  004122ad. Used for the in-mission escape menu; during demo playback the
  style bit DAT_00412644|0x80 is set.
- `menu_frame_style_none` 00411e51 - bare text with font-metric underline.

Color state is 0x36 bytes copied into DAT_004181c6 by `menu_colors_load_default`
0041229a / `menu_colors_load_alt` 004122ad.

Frontend screen artwork is selected separately from the frame style. Screen
transitions patch byte 6 of the mutable filename string at 00411e44 - the
base spelling is `PANEL_OB.PCX`, with the badge character after the
underscore set to `O` or an aviator-badge digit - and call 004c0b43 with a
second background PCX filename pointer in esi. String-table entries used by this path include
`COM_BK01.PCX` at 004be6d8, `CMOFLUFF.PCX` at 004be6e5, `CMOFLUF2.PCX` at
004be6f2, and the intro video name `HINTRO.KDV` at 004be725. 004c0b43 loads
the panel/background pair, installs the shadow menu style during the
transition, scales or direct-copies it to the active resolution, then tears
down the temporary bitmaps; 004c02ae is the corresponding screen-state
teardown path.

## 2. WC3.MNU grammar

### 2.1 Menu blocks

```
>MNUname<flags        - starts a menu record; `<` alone ends it
>BAR0 … <             - the in-mission menu bar (horizontal layout)
>MAIN< … <            - the frontend duty-roster menu
plain lines           - text lines; lines beginning with '|' carry escapes
xxxx~TOKEN            - menu item label xxxx, action token (up to 8 chars,
                        scanned past when rendering - 00412985 `~` handling)
```

A trailing `<` after the menu name on the same line (e.g. `>MAIN<`) or `<v`
appears on several definitions; `>NAME<v` is the pilot roster. Menu records
are validated by `font_menu_record_validate` 004138e4 (CR terminator within
255 bytes, else "FONTMGR Invalid Menu"). Layout is computed per menu by
`menu_layout_vertical` 004138f9 (item rects into DAT_004135d0–004137d4,
centered vertical bounds) or `menu_layout_horizontal` 00413af7 (menu-bar
layout, sets DAT_00412628); both fatal "FONTMGR Menu Not Found" for missing
names. `menu_frame_draw` 00413c43 renders frame + items + text each frame.

Special fixed tables the parser extracts (`mnu_tables_load_parse` 004c0e20):
the `>NAME` block's ten `xxxxxxxxxxxx~PLxx` lines become the 10 pilot-name
slots (12 chars each, copied to DAT_004be530-family tables), the `>CMAC`
block's nine lines the chat-macro slots, the `>PHON` block's five the modem
phonebook. The x-filler characters are placeholders overwritten at runtime.

### 2.2 Pipe escapes (render/measure pair 00412985/0041302f)

Color/weight (select one of the 8-byte shade-ramp records built by
`standard_color_ramps_build` 0041b86b; ramps at DAT_0041b7c0–868):

```
|w |l |x |d |r |g |b |y |o     white/light/x/dim/red/green/blue/yellow/orange
|cXY                               colorize through the 10x10 campaign
                                   availability grid copy at 0041286c:
                                   index (X&0xf)*10 + (Y&0xf) - this is how
                                   locked/available/complete mission lines
                                   get different colors in MISx menus
```

Structure/layout:

```
|-            separator: invokes the title/underline callback, resets metrics
|.|<|>        justification mode: DAT_00412625 = 1 centered / 2 left / 0 right
|&            center current line horizontally in the frame
|;n           tab stop: x moves to (n&0xf)/16 of frame width
|,            column advance to next 1/8-width stop
|/            page break check - stop rendering if 5 lines past bottom
              (multi-page briefing text uses BACK/NEXT)
|=            sets DAT_00412621 (CR-render mode flag)
|0..|9        select font bank entry (digit + resolution-class DAT_00412627)
              & 0xf - the 9 shipping fonts HUD5-32/HELV8-24 in width tiers
|{file.pcx}   inline PCX image block, half-size below 0x141 width
```

Variables and numbers:

```
|$x           string variable: pointer table DAT_0041266c + (x&0x1f)*4, max
              16 chars. Known: |$@ pilot name, |$a/|$b player names in kill
              messages, |$z network wait target
|#x0          decimal number from stat slots (width by trailing digit);
              |## = hh:mm:ss mission time. Letters a/b/d/g/s/t map onto the
              DAT_0041259c-a8 stat slots filled per-screen
|X<op><n>…    variable expressions - see §2.3
```

### 2.3 Menu variables and conditional text

A byte array of variables lives at DAT_0041262b, indexed by letter:
index = letter & 0x1f (A=1 … Z=26). A second bank exists for two-letter
names: if the first letter is immediately followed by 'A', the index is
first-letter-index + 0x20 - so AA=33, BA=34, GA=39, KA=43, MA=45, NA=46.
Values in use (from the MNU): A video-mode availability bits, AA com port,
B bit-flags (CD present bit7, melee bit6/5, in-mission bit2/3…), BA browser
vs client, C clouds, D terrain detail, E terrain resolution, F flight-model
select, G sound volume, GA menu music, I flight model easy/advanced,
J joystick, K team-mate orders, KA team-mate state, L gamma, M in-game
music, MA IP remote control, N foreground detail, NA network-join state,
O object quality, P screenshot/dump flags, Q control bits, S stats,
T throttle/pedal flags, U aviator-badge index, W rank index, X edit-menu
enable, Y bit-flags (in-mission, playback, full screen…), Z video mode.

Test operators (evaluated during rendering by `font_variable_parse`):

```
|X=n  var == n        |X!n  var != n       |X<n  var < n    |X>n  var > n
|X.n  bit n set       |X:n  bit n clear    |X+n  var nonzero
```

Suffix semantics after `<op><digit>`:

- lowercase letter - if the test is TRUE the letter is emitted as a color
  escape (conditional coloring, e.g. `|Y.2g` colors an enabled in-mission
  item green); if false, nothing.
- `<` - if TRUE, the remainder of the line is skipped (conditional text).
  `|X:0<|g Edit` therefore hides the Edit entry while X bit 0 is clear and
  exposes it when the bit is set; `|I=0<` hides the overtorque-limiter row in
  the easy flight model.
- `!` - if TRUE, skip the rest of the line - used for whole-line conditional
  visibility. `|B:7!` hides CD-dependent entries when the CD-present bit is
  clear; `|A:0!` hides unavailable video modes; `|W!0!`…`|W!4!` select the
  one service-record rank whose index fails the not-equal test; `|KA!0!`…
  gates the team-mate order list.

Write operators (executed on item activation in the menu input core
FUN_00458911):

```
|X=n   assign                     |X.n   toggle bit n (xor 1<<n)
|X+n   increment cyclically 0..n  |X-n   decrement cyclically (wrap to n)
|X     (bare) toggle xor 1        two-letter forms identical via the +0x20 bank
```

The cyclic direction is picked by which mouse button / key activated
(DAT_00458894 == '-' selects decrement). Volume sliders `|G>0…|G+7` are
exactly this mechanism: each segment shows colored if level > segment index,
activation increments/decrements cyclically 0..7.

Startup defaults are written in `menu_shell` init: C=2(?) etc. - variables
D(0041262e)=1… observed: idx3=1, idx4=2, idx15=2, idx7=5, idx13=2, idx39(=GA?)=3,
idx12=2, idx26=3 - then patched by hardware detection (video memory, CD
presence bit-ops on DAT_00412643/44, DAT_0041262d |= 0xc0 with bits cleared
when devices missing).

## 3. Frontend structure (retail WC3.MNU)

### 3.1 Screen tree

```
Pilot Roster   >NAME   - 10 slots PL00-PL09, "'DEL' enters name"
Duty Roster    >MAIN   - "Duty Roster for |$@":
    Training Flights       ~MIS1 → >MIS1  6 missions  c1m1..c1m6
    Silver Operations      ~CAM1 → >CAM1 → MIS2..MIS5 (4 campaigns × 8)
    Gold Operations        ~CAM2 → >CAM2 → MIS6..MIS0 (5 campaigns × 8)
    Special Operations     ~MISA → >MISA  6 missions  c1m0..c6m0
    Load User Mission      ~USER - *.MRF file dialog, mounts user archive (004da900)
    Multi-Player War Games ~MULT → NovaWorld/IPX/Modem/Serial + chat macros
    Comanche Overview      ~OVER - video-mode/test loop (004c1c6c)
    Service Record         ~SERV - rank/flight-time/score summary
    Credits                ~CRED - scrolling CREDITS.TXT over CREDITS.PCX
    Re-Enlist              ~NAME - back to roster
    Request Leave          ~EXIT - quits
```

Mission lines inside MISx menus are lowercase tokens `~c1m1` etc.; those are
not in the dispatcher table - they fall through to the generic launcher that
copies the token into the asset names. Campaign menus MIS2..MIS0 are keyed by
token `MISx`; `MP01` is aliased to `MIS1` in the dispatcher for melee.

The multiplayer branch is ordinary FONTMGR navigation until a wire transport
is required:

```
> MULT  Multi-Player War Games
    NovaWorld          ~NOV0 → >MNOV  Browser / NovaWorld Client radio, Connect
    IPX Network        ~IPX1 → >MIPX  Join an IPX Game / Host an IPX Game
    Modem              ~MOD3 → >PHON  five PL00-PL04 phonebook entries, Wait for Call
    Serial             ~SER4 → >MSER  COM1-COM4 radio, Join/Host a Serial Game
    Define Chat Macros       → >CMAC  nine F1-F9 macro entries
```

Browser/client selection writes the two-letter `BA` variable and COM-port
selection writes `AA`; these are ordinary menu-variable writes persisted in
the `C3.SAV` image. The connect/host/join/answer leaves are the transport
operations. The Rust host implements none of the retail transports, so it
does not navigate this subtree at all: the `~MULT` row in `>MAIN<` jumps
directly into the cg-server/TCP connect screen (server entry, lobby
browser, joined-lobby ready room), and BACK from that screen returns to
`>MAIN<`. The `>MULT<` record and the `MNOV`/`MIPX`/`PHON`/`MSER`/`CMAC`
records remain in the retail script data but are unreachable interactively,
and the phonebook/chat-macro fixed-width editors are not carried.

### 3.2 User missions (`~USER`)

The retail action suspends the frontend shell and calls the Win32
`GetOpenFileNameA` wrapper at 004d7920. The dialog title at 004bf108 is
`User Missions`; the extension argument at 004bf104 is `MRF`, producing the
`User Missions (*.MRF)` filter through the `%s (*.%s)` format at 004e4310.
Cancel returns to the invoking menu loop without changing the asset stack.

A selected `.MRF` file is a mission archive consumed by the PFF archive
loader. The oracle first closes any existing user archive in DAT_004e748c
through 004da9f0, then opens the replacement through 004da900 and registers
it in the user override slot through 004d51b0. If the open fails the stale
archive remains closed and the frontend resumes. On success the launcher
uses the fixed in-archive stem `USER.MIS` at 004be69f - the archive file
name is not the mission stem. The same override path is used for a
command-line file whose extension bytes are `.MRF`; a non-archive
command-line string is instead treated directly as the mission stem.

The Rust host does not use a platform file dialog. Its generated `>USER`
script record scans direct `.MRF`/`.PFF` files in the game directory and a
shallow `<game>/missions` library - archive files plus one level of mission
folders containing loose `STEM.MIS` bundles. Retail stock archives are
excluded from the root scan. Each discovered `.MIS` stem becomes a row; this
preserves retail `USER.MIS` packages while also loading cg-server `.PFF`
exports whose stems are not `USER`. Selection replaces the single VFS user
override (archive or loose directory), so repeated selections do not
accumulate stale layers, then enters the ordinary preflight flow for that
stem. Escape/back pops the generated record and restores the invoking script
record; mission exit restores the browser row through the same script-stack
mechanism as the campaign pickers.

### 3.3 Pilot roster and persistence (C3.SAV + C3.NAM)

Persistence is **two files**, both whole-image memory dumps written by
`savegame_file_write` 004c1a7e (two `file_write_whole` 004cde75 calls)
whenever the in-game escape-menu shell unwinds (mission exit, abort,
restart, playback transitions). There is no user-visible "save" command;
completing or leaving a mission rewrites both files opportunistically.

- **`C3.SAV`** (string 004be7f6): 64 bytes, the FONTMGR/menu variable image
  at 0041262b - preferences (clouds, detail, volume, gamma, video mode,
  flight-model select, joystick). Startup reads accept a file of size ≤64
  and overlay it onto the default block, then sanitize runtime bits
  (X bit 0 cleared, hardware bits recomputed).
- **`C3.NAM`** (string 004be7fd): exactly 1748 (0x6d4) bytes, the
  pilot/career/menu-state image, loaded only when the file size is exactly
  0x6d4, and loaded BEFORE WC3.MNU string slots are initialized (004c0e20
  copies persistent strings into mutable slots). Exact FILE layout
  (little-endian, no header/checksum), validated byte-for-byte against the
  shipped retail `C3.NAM` - note these file offsets are 4
  higher than the raw memory-global deltas because the image base is not
  004c125c:
  - 0x000: selected pilot index dword (clamped to 0 if >9)
  - 0x004/0x008/0x00c: runtime menu scratch dwords (garbage in the shipped
    file - uninitialized memory captured at write time)
  - 0x010: pilot names, 10 × 12 bytes, left-aligned, 0x1e fill after the
    text (0x1e = blank/inactive). Shipped defaults: Stinger, Wolfblitz,
    Viper, rest empty
  - 0x088: mission-menu cursor table, 10 screen rows × 10 pilots (zeros in
    the shipped file)
  - 0x0ec: campaign grids, 10 pilots × 100 bytes. VALIDATED: shipped file
    has 'o' at column 8 of rows 0 and 2-9 of every pilot, all else 'g' -
    exactly matching `pilot_record_reset`
  - 0x4d4: modem phonebook, 5 × 20 bytes (first shipped entry "555-1212")
  - 0x538: ten menu-state/cursor dwords (multiplayer root cursor, vote
    state, phonebook/duty-roster selection, CAM1-4 submenu cursors indexed
    by DAT_004c1258 & 0xf, chat-macro selection)
  - 0x560: chat macros F1-F9, 9 × 28 bytes. Shipped defaults include
    "You suck through a straw!", "Cover me!", "I'm going in!",
    "Um... You go first.", "I've been hit!", "Where's a FARP?",
    "Your mother shoots better!", "This game rocks!"
  - 0x65c: career score per pilot, 10 dwords
  - 0x684: career flight ticks per pilot, 10 dwords
  - 0x6ac: career kills per pilot, 10 dwords - ends exactly at 0x6d4

Per-pilot grid states: `'g'` = available, `'o'` = locked, `'b'` = beaten.
`pilot_record_reset` 004c1930 fills the grid with 'g' then writes 'o' at
column 8 of rows 0 and 2-9 (no row1 col8 - training row has no c18).
`pilot_profile_select_load` 004c19cf copies the selected pilot's grid and
strings into active tables. `pilot_name_edit_commit` 004c122c: DEL on a
roster slot runs the line editor (`menu_text_input_edit` 004c0fa6 -
insert/delete/backspace/cursor movement, ESC restore, Enter accept) then
resets the record. The same fixed-width editor is the local frontend edit
mechanism for the PHON phonebook entries (20 bytes) and CMAC chat macros
(28 bytes): entry blanks the working buffer, printable input overwrites the
cursor cell, Escape restores the original bytes, and Enter accepts. ENTER on
an inactive PHON row enters the editor; ENTER on an active row is the modem
dial operation. In CMAC, DEL is the edit verb while ENTER terminates the
record invocation and returns to the multiplayer root.

- `campaign_mission_grid_update` 004bf556 scans each row left-to-right
  from column 1: the FIRST non-'b' byte - if 'o', converted to 'g' - stops
  the scan. Consequence: columns 1-7 of each campaign start available
  simultaneously (they are 'g' from pilot reset, so the scan stalls at
  column 1 and progression is per-row sequential as 'b' bytes accumulate);
  column 8 starts locked ('o') and unlocks only when columns 1-7 are all
  beaten. Column 0 (special operations) is never scanned - always
  available. The grid bytes are copied into the FONTMGR color string at
  0041286c so `|cXY` escapes color each menu line by availability. The
  launcher refuses missions whose grid byte is 'o'.

  The Rust host derives aggregate completion colors at presentation time,
  beyond the literal fixed color escapes carried by the retail parent rows:
  a combat campaign action row (`MIS2`..`MIS9`/`MIS0`) is blue when grid
  columns 1..8 in its row are beaten; training (`MIS1`) is blue when row 1
  columns 1..5 are beaten, excluding the unwinnable Free Flight column 6;
  Silver Operations (`CAM1`) is blue when rows 2..5 are complete; Gold
  Operations (`CAM2`) is blue when rows 6..9 and row 0 are complete; and
  Special Operations (`MISA`) is blue when column 0 of rows 1..6 is
  beaten. These are derived display states, not additional persisted grid
  bytes.

- `mission_score_accumulate` 004b76e0 (mission end): score = objective-lane
  depletion × 100 + high-priority target kills × 20 + ordinary bad-team
  kills × 10 − fratricide × 100, clamped ≥0, +2000 on win; zeroed entirely
  if the command/cheat counter is nonzero. Early return in multiplayer or
  playback - no career writes. On a
  legitimate single-player win the grid byte for the flown mission is set
  to 'b' (not gated by the cheat counter - only the score is). Career
  score/flight-ticks/kills accumulate unconditionally on mission end.
- Service record (>SERV): rank indices are COMPUTED in menu_shell from the
  count of 'b' bytes in the grid: W (warrant-officer rank 0–4) =
  (count>0xf)+(count>0x19)+(count>0x31)+(count>0x3f) - thresholds 16/26/50/64
  missions; U (aviator badge 0–3) = (count>6)+(count>0x25)+(count>0x4f) -
  7/38/80. Displayed as Warrant Officer → Master Warrant Officer-5 and
  Army/Senior/Master Aviator plus flight time `|##`, successful training
  `|#a0` / combat `|#b0` missions, confirmed targets `|#t0`, total score
  `|#s0`. The record has no selectable rows: the dispatcher displays it and
  waits on the shared input-event queue. Keyboard or joystick-button input
  dismisses it, except scan-code 0x46 (Scroll Lock), which is discarded and
  leaves the record open; dismissal returns to the invoking menu flow.

### 3.4 Attract mode

The roster/frontend idle loop counts DAT_004e85a8 ticks with no input; at
0x1c20 (7200) it enters LAB_004c2145: sets DAT_004be601=1, patches the
attract mission token into the asset names and launches a mission in demo
playback - the attract loop. Any key returns to the frontend.

## 4. Preflight (loadout screen) - loadout_screen_run 004bc380

Runs before every single-player non-attract mission launch. The 004bf72e
gate requires DAT_004be601==0, player count < 2, DAT_0040cacc==-1, and an
empty command-line mission string at DAT_0040cb44. The `~USER` dialog path
does not write that command-line string, so user missions use this same
preflight flow. Not run for multiplayer. Artwork: `buttns.pcx`,
`cc_scrn5.pcx`, `com3_ldn.pcx`, plus the per-mission map image named inside the .ORD (`c1m1_c.pcx` for C1M1 -
the same color-map PCX as the terrain, so the overview map IS the terrain
color map). Resources: `.ord` and `.jim` files named after the mission.

### 4.1 .ORD format (plaintext, per-mission; C1M1.ORD examined byte-exactly)

```
header text with pipe escapes:
    campaign/mission title lines, local time + weather line,
    "|x|-" separators, "Attack Configuration (EFAMS)" fixed-loadout
    summary block ("500 ROUNDS / 44 ROCKETS / 2 STINGERS / 2 HELLFIRES"
    for C1M1), then the narrative briefing body with |< justification
    and |/ page breaks
>>>>                          - delimiter: end of briefing text
objective names, one per line (Bridge / Oil Tanks / FARP Dixie / …)
<<<<                          - delimiter
<mapimage>.pcx                - overview map filename
waypoint caption lines, one per line (FOB Viper / 1-Start Point / …)
```

The loader (004bc380) null-terminates the briefing at `>>>>`, links lines
between `>>>>`/`<<<<` into objective item records, and everything after
`<<<<` is the map filename line + waypoint caption lines, each caption
pointer stored into successive 9-byte item records.

### 4.2 .JIM format (binary, per-mission)

9-byte records in two groups:

```
+0  u8   class/flags (0x01 player and 0x7f waypoint in group 1;
         objective classes observed in retail data include
         03/05/06/07/08/09/12/13/14 hexadecimal)
+1  i16  x on the overview map
+3  i16  y on the overview map
+5  u32  ordinal linking the record to objective/waypoint caption lines
```

The first group runs to a zero class byte. That terminator occupies a full
nine-byte record stride in the oracle load path. Objective records begin
after the stride and run to a second zero class byte; unlike the first
terminator, this is a single byte immediately before the caption-slot area.
The caption area contains one fixed 16-byte string slot per first-group
record, followed by a trailing zero byte in retail files.

In C1M1 the first group has 11 records: one class-01 player marker followed
by ten class-0x7f waypoint markers. Four objective-marker records (classes
09/14/05/08 in C1M1) follow the zero sentinel, then fixed 16-byte string
slots ("Player", "1-Start Point", "2-CP Alpha", …). The embedded string
slots are effectively fallback/legacy captions: the loader overwrites the
first group's +5 fields with pointers to the caption lines after the map
filename in the `.ORD`, in record order. For the post-sentinel objective
records it instead treats +5 as the objective ordinal and replaces it with
a pointer to the matching objective name between `>>>>` and `<<<<`. Thus
the `.ORD` text wins for both waypoint captions and objective captions when
present. Hit rectangles and text positions in the loadout UI are
fixed-point scaled from a 640×480 design resolution by DAT_004bc250/254
(`loadout_hitrects_scale` 004be117 etc.).

### 4.3 Interaction and control tables

Mouse-driven (`ui_mouse_hit_test` 004b85e5, software cursor compositor
004b86c0/004b8850) plus keyboard hotkeys mapped through DAT_004bc374 by
`loadout_input_dispatch` 004bd1b0. The screen is a custom modal loop at
LAB_004bcb1d: every iteration calls the active render callback through
PTR_FUN_004bc2a8, then waits until DAT_004e8590 - a 120 Hz tick
accumulator - advances four units (~33 ms, so roughly 30 iterations per
second), samples mouse/keyboard input, and dispatches controls through
004bd1b0. When a dispatch activation leaves the map pan countdown
DAT_004bc320 clear, the loop re-enters the hit-test/dispatch block
without the redraw wait, draining queued inputs back-to-back until an
activation arms the countdown or the queue empties. The initial state
uses the root
control table at DAT_004b9db8 and redraw callback 004bd974; activation
handlers switch PTR_DAT_004b9db4 and PTR_FUN_004bc2a8 to the subpage tables
and redraw paths. Static strings include BACK, Hellfires, Stingers,
Rockets, Reset (004be1ec tables).

Control-table records are ten dwords each and are terminated by a -1 first
dword. The first four dwords are the hit rectangle `(x0,y0,x1,y1)`; the
fifth is the key/scancode word; the sixth is the callback pointer; the
remaining fields carry auxiliary state/flags. `loadout_input_dispatch`
walks records in steps of 10 dwords and uses the sign bit of record flag
fields as an enable/visible bit.

Briefing paging is dynamic, not a precomputed page list. The box-text
render tracks the overflow byte DAT_004bc321 (set when the measure pass
aborts on the bottom guard or a `|/` break within five cell heights of
the bottom) and the page-top stack DAT_004bc2c0 with depth byte
DAT_004bc2bc capped at 0x50 bytes - 21 pushes. PageBack 004bd9f2 pops the
stack onto the current top DAT_004bc230; PageForward 004bda1b fires only
while DAT_004bc321 is set, pushes the current top, and recomputes the next
top with the render's own `top − stop + box_top` arithmetic. Once the
rendered page stops overflowing the tops saturate and paging ends - the
oracle derives the page count from the text itself.

Map-page pan (redraw callback 004bcb8a): DAT_004bc220/004bc224 is the
world-coordinate pan origin and DAT_004bc280/004bc284 the per-tick
velocity. The four edge-strip callbacks (004bdb93/004bdc03/004bdbcc/
004bdc3c, also bound to the arrow-key scancodes) set a one-tick velocity
of `DAT_004bc24c >> zoom` - 16 px at 1X - clamped per axis against the
record-extent bounds DAT_004bc2ac..b8, and arm the countdown
DAT_004bc320 = 1. Every redraw with no latched control (DAT_004bc2a0 == 0)
then integrates pan += velocity; when the countdown reaches zero the
velocity re-aims at centering the selected .JIM record -
`(record − view_half >> zoom − pan) / (0x1e >> zoom)` - for another
30 >> zoom ticks. The recenter is unconditional: manual pans are temporary
peeks that glide back to the selected marker about a second after input
stops. Selection records (PgUp/PgDn/Home/End, map click) move
DAT_004bc234/004bc238, and the next idle redraw recenters on the new
marker.

Host deviation: `[menu] map_free_pan` in comanche.cfg suppresses the idle
re-aim so manual pans hold position; selection changes still re-aim.
Stick pan is likewise a host extension - the configured `menu_axis`
stick's held deflection injects the arrow keys once per modal tick.

Three control-table regions matter:

- DAT_004b9db8 - the root template. All 0x1d1 dwords beginning here are
  copied to DAT_004ba4fc on entry and copied back on exit so the normal
  menu-bar system is unaffected.
- DAT_004b9efc - a 15-record subpage table installed by the activation
  path at 004bda67. It contains the small ordnance increment/decrement
  callbacks 004bddae/004bddba/004bddc6/004bddd2/004bddde/004bddea plus
  higher-level loadout handlers.
- DAT_004ba158 - a 16-record subpage table selected by the other page-
  activation paths.

The loadout state uses three control groups at DAT_004ba1f8, DAT_004ba248,
and DAT_004ba298, with additional 0x10-byte hardpoint records at DAT_004ba3dc
and the mouse/template copy region. The small callbacks ultimately funnel
into `loadout_control_cycle_state` 004bddf6. Quantity state is packed in
DAT_004bc310/314/318: the low byte is the current cycled count and the next
byte is the target/default count. The callback pairs are byte-exact:
Hellfires at DAT_004bc310 decrement/increment by 1, Stingers at DAT_004bc314
by 2, and rockets at DAT_004bc318 by 4; addition and subtraction wrap in the
count byte.

Each positive or negative activation consumes or releases one hardpoint slot,
so the family quantum is also the per-slot load: one Hellfire, two Stingers,
or four rockets per slot. The auxiliary table has 14 slots. The first six
are internal and always available; the remaining eight are EFAMS external
slots. DAT_004ba43c is both the EFAMS boundary/state dword and the first
dword of external slot zero: its sign bit set terminates positive hardpoint
scans after the six internal slots, while sign clear permits scans through
all 14. Positive cycling allocates the first free active slot and disables
all three increment controls when no active slot remains. Negative cycling
scans backward for the last slot occupied by the matching family, marks it
free, and re-enables the increment controls.

Initialization (`loadout_control_state_init` 004bdf37) restores the mission
header's EFAMS boundary, frees all 14 slots, clears the low count bytes,
then positive-cycles Hellfires, Stingers, and rockets in that order until
each current byte reaches its target byte or hardpoints are exhausted. The
same routine is the Reset control. The EFAMS toggle at 004bdec6 closes the
boundary by decrementing away every occupied external slot before marking
EFAMS off; reopening EFAMS exposes empty external capacity but does not
restore the removed ordnance. No separate weight rule is evidenced by this
control path; the decoded constraint is slot count plus family package size.

Before reading `.ORD`, 004bc380 positions the already-open mission-header
line parser at the stores block and reads:

- header line 19, rockets, into DAT_004bc318;
- header line 20, stingers, into DAT_004bc314;
- header line 21, hellfires, into DAT_004bc310;
- header line 26, Show EFAMS, into the sign bit of DAT_004bc31c
  (zero sets the sign bit; nonzero leaves it clear);
- header line 34, the second `Future Use` field, into DAT_004bc375.

Training missions C1M0/C2M0/…/C6M0 have header line 34 set to 1; ordinary
combat missions generally have 0. When nonzero, 004bc380 skips
`loadout_control_state_init` 004bdf37, so the adjustable-loadout state is
not initialized. At mission load, 00436930 copies byte(DAT_004bc318) into
DAT_0042e1d4 (rockets), byte(DAT_004bc314) into DAT_0042e1d8 (stingers),
byte(DAT_004bc310) into DAT_0042e1dc (hellfires), and the inverted sign bit
of DAT_004bc31c into DAT_0043621f (Show EFAMS) for eligible single-player,
non-attract runs. Thus the preflight screen writes player-adjusted values
back over the mission-header defaults before object initialization.

The `.INF` file's `>TEXT` block ("Welcome to Fort Rucker… Downloading
Mission Parameters…") is the mission-loading screen text shown while assets
load (cf. the >LOADv MNU record); the `>RMxx` blocks in the same file are
the instructor/radio message texts the trigger script references. After the
preflight modal accepts a mission, the launch tail installs the static
splash transition before reading the `.INF`: `004bf7f1` loads the
`CMOFLUF2.PCX` string pointer into esi and `004bf7f6` calls the
panel/background transition loader `004c0b43`. The block header carries the
same `v` bottom-anchor layout flag as `>LOADv`: the whole block - title
line, `|-` boxed separators, and body/status lines - renders as one
measured boxed frame at `HEIGHT - frame_h - HEIGHT>>4` over that splash
artwork, exactly like a boxed script record (menu_frame_style_boxed, not
the shadow/panel-sprite style used by the NAME-family captures). The retail
`mission_loading.png` reference shows this geometry and backdrop: the
CMOFLUF2 close-up Comanche/fireball image with a ~311×95 panel at
x164–474, y355–450 for C1M1's six-line block.

## 5. Mission-end flow

### 5.1 End-of-mission detection

Win/lose flags are the byte pair DAT_00462c16 (win) / DAT_00462c17 (lose),
set by triggers or object destruction; the input sampler (004acde8) watches
their sum and injects command tag 0xf when either becomes nonzero. Player
death: hitpoints (DAT_0046cd80)[player] < 1 → win flag cleared. The debrief
activates (DAT_004b3ba0/004b3ba1 nonzero) and normal input is partially
preempted; the pilot can end the mission with 'E' per the banner.

### 5.2 Debrief rendering - debrief_screen_render 004b0e79

Banner selection (menu record names patched into the font system):

- `MWIN` "Objectives Complete - Press E to End" - win flag set;
  `MWIZ` variant without the press-E line when DAT_004b3ba0 (used during
  playback/non-interactive)
- `LOSE` / `LOSZ` - objectives lost
- `MDOA` "Comanche Down, Mission Failed" - single-player, 0xb3 (179) ticks
  after death, player hull < 1
- `WFOP` "Waiting for |$z" - multiplayer waiting-for-players state

Then the `>STAT` page (single player):

```
DeBriefing for |$@
Mission Targets: |#g0 of |#t0     Flight Time: |##
Other Units Destroyed: |#a0       Other Targets Destroyed: |#b0
Fratricide: |#d0                  Mission Score: |#s0
Press 1 to Restart, 2 to Exit Mission, 3 to Playback
```

stat slots filled from the objective census and per-player counter arrays:
DAT_0043a7a0 counts player-caused mission-objective kills, DAT_0043a6d8
high-priority bad-team target kills, DAT_0043a6b0 ordinary bad-team unit
kills, DAT_0043a700 fratricide/losses, and DAT_0043a728 teamless neutral
units - these are the 0x46 dword slots zeroed by `kill_stats_clear` 0043a69e
at mission start. Multiplayer uses `>MPS1`/`>MPS2`
("Melee Ranking", per-player Kills/Deaths rows) or `>COP1`/`>COP2` (co-op
"Comanche Team DeBriefing" Targets/Other/Deaths rows), drawn as a boxed menu
frame with one row per player in rank order (table DAT_004b7bbc).

Debrief keys (scancode-row digits - the input layer delivers extended keys
by scancode): 1 = restart mission (re-init + fresh demo recording),
2 = exit mission (toward frontend), 3 = playback the just-finished recording
(`demo playback` path, command tag 0xe). Fun: key byte values 2/3/4 in the
decompile are the scancodes of digits 1/2/3.

### 5.3 Scoring - mission_score_accumulate 004b76e0

```
objective_kills = initial_objective_count - remaining_objective_count
score = objective_kills*100 + high_priority_target_kills*20
      + ordinary_bad_team_kills*10 + fratricide*(-100)
score clamped >= 0; +2000 if mission won; forced 0 if DAT_004be5fc
(playback/cheat-active flag - scoring is suppressed for non-legit runs)
```

The high-priority target counter is DAT_0043a6d8 and the ordinary bad-team
counter is DAT_0043a6b0. Their sum is the career-kill increment. Elapsed
mission ticks are accumulated separately into career flight time and are not
part of the mission-score product.

Kill bookkeeping `0043a7c8` charges the victim's old unit once, rewrites that
unit byte to 0x1f, and independently decrements a nonzero objective lane.
Attribution reads the victim's owner-link slot DAT_0049ed80; only owner slots
0..9 receive player-counter writes. Player-slot victims charge DAT_0043a750
when the owner is a different player slot. Non-player victims with bad-team
bit 0x40 charge DAT_0043a6d8 when high-priority bit 0x20 is also set and
DAT_0043a6b0 otherwise; without bit 0x40, good-team bit 0x80 charges
fratricide DAT_0043a700 and teamless victims charge neutral DAT_0043a728.
Player deaths are victim-indexed in DAT_0043a778. Fatal central damage
`004aa0ab` rewrites the victim owner link only when a positive victim
hitpoint cell becomes zero or negative; exact equality is fatal, and later
hits against an already nonpositive victim neither accumulate damage nor
overwrite attribution.

Multiplayer ranking key = kills*2 - deaths per player; rank order written
into DAT_004b7bbc table, DAT_0040eb34 = local player's place.

Career writes (single-player, non-playback only):

- on a win in a campaign mission (token 'C','M' letters): grid byte at
  campaign-row (be6b6&0xf)*10 + mission-digit set to 'b' - progression.
- career totals accumulate: score into DAT_004c18b4, elapsed ticks into
  DAT_004c18dc, kills (both categories) into DAT_004c1904.
- NovaWorld sessions additionally format the stats submission template
  (`debrief_stats_text_update` 0040f9b6): "TIME=hhh:mm:ss MISS=1234 TYPE=0
  RANK=r HKIL=… HDIE=… KILL=… CHTR=… FLT=… SCR=… VER=3.51.11 CD=0 CO=0
  NAM=xxxxxxxxxxxx".

Exit path: `frontend_session_cleanup` 004b7a80 → menu teardown → back to the
duty roster; `savegame_file_write` 004c1a7e persists C3.SAV.

## 6. In-mission escape menu - in_game_escape_menu 004b72c2

Invoked from the mission input loop on ESC (byte 1). On entry: saves
screen/palette state (00458bf3), installs the boxed or shadow frame style,
and runs the MNU bar menu `BAR0` horizontally across the top:

```
Game      BAR1:  Exit Menu~_ESC · Restart Mission~RMIS · Mission Playback~REVP
                 · Takeover Playback~TAKE · About Comanche Gold~ABOU
                 · End Mission~ABRT · Disconnect~DISC (mp) · Exit Game~EXIT
Control   BAR3:  joystick select, throttle/pedal enables, reverses, mixing,
                 cyclic limit, hat-switch mode
Options   BAR4:  Easy/Advanced flight model, HMD help labels, full-screen
                 target window, overtorque limiter, hover hold, v-stab
Detail    BAR2:  clouds, object quality, terrain detail/resolution, blade
                 visibility, sound/menu-music/in-game-music volumes,
                 foreground detail
Video     BAR6:  full screen, 640×480 menus, gamma, resolution list incl
                 stereo modes
Edit      BAR5:  (retail: hidden unless var X bit0 set - the DC99 mod merely
                 unhides it) recording controls, save .POS, clear objects,
                 set win flag, IP remote, screen dumps, freeze universe,
                 invulnerability, FM select
```

Token handlers (all byte-verified in 004b72c2; each is gated on the
in-mission variable bit DAT_00412644&4 and most are single-player only
(DAT_0040eb48 < 2)):

```
_ESC   resume: restore screen state and close the menu
RMIS   restart mission: re-init (00451228+004c0a49) + demo_record_start
REVP   restart + demo playback state 6 (free camera - see §7)
RECP   restart + demo playback state 2 (recorded camera - edit menu)
RECL   restart + demo_playback_start (loads <mission>.REC from disk)
TAKE   takeover playback: demo_record_toggle 004b81aa, no restart
RECW   write the recording buffer to disk (004b8183/004cde75)
ABRT   end mission: injects command tag 0xf (0xe if already in debrief)
       through the control frame, returns to mission so the end flow runs
DISC   multiplayer: sends the 4-byte 'DIE' notification then tears down
       to the frontend
EXIT   quits the game immediately
MAIN   (internal) return to the duty-roster frontend
EASY   easy-flight bits DAT_0041263c |= 0x3b        JOYC  joystick recal
SWIN   set win flag + write 'b' into the pilot grid (editor cheat)
ECLR   wipe the object table                       SMIS  save .POS file
MEOW   play sound 0xff00 (easter egg)
ABOU   modal about-screen loop inside the menu
```

The sim keeps advancing and rendering behind the translucent shadow menus -
the bar is an input-capturing overlay, not a mode switch or simulation
freeze. The Windows Pause/Break key is the separate sim-freeze control; it
suppresses mission simulation quanta without opening BAR0.

## 7. Mission recording / playback / takeover

### 7.1 The control frame

`FUN_004acde8` builds the canonical 8-byte-per-frame input every tick -
the same frame that feeds the flight model, the lockstep networking, and
the demo recorder:

```
_DAT_004acd18 dword:  bytes 0-2 = cyclic axes packed ((v+4)>>3, ±0x7f clamp),
                      byte 3 = collective lever (10-bit throttle >>2 form)
_DAT_004acd1c dword:  weapon-select nibbles + button bitfields
                      (acd1d/acd1e/acd1f bits: fire, target, gear, bay…)
```

Special commands replace the frame when DAT_004acd24 is nonzero: the tag is
encoded as acd1d = tag<<1|1 - 0xc carries DAT_00449b38, 0xd carries the
parameter dword DAT_004acd08 (e.g. lock-altitude value (n+8)*0x15555 typed
into the lock-alt prompt), 0xe/0xf are the playback/end-mission commands
injected by the menu system. Recording-frame cadence is one input generation
per twelve simulation ticks (5 Hz at the nominal 60 Hz simulation rate), not
one record per simulation tick.

### 7.2 Recording

`demo_record_start` 004b8057 - runs automatically at every mission start
(and restart): allocates 0x12320 bytes at DAT_004b7f74, writes magic
`'C3rm'` (0x6d723343) at +0, mission token dword at +4, state
DAT_004b7f80=1. Per frame (FUN_004acd26) appends 9 bytes at base+8+N*9:

```
+0 dword  control frame acd18
+4 dword  control frame acd1c
+8 byte   camera mode DAT_00412641
```

Recording stops silently when the payload write offset reaches 0x12318.
Offsets exclude the 8-byte header, so capacity is exactly `0x12318 / 9 =
8280` input generations, or 27.6 minutes at five generations per second.
`RECW` writes the
buffer to `<mission>.REC` (filename template "DEMO.REC" at 004b7f81 with
the first 4 bytes overwritten by the mission token).

### 7.3 Playback

The in-mission menu token dispatcher byte-decodes the replay actions as
follows [BYTES]:

| token | action |
|---|---|
| `RECL` | restart/reset helper 00451228, menu helper 004c0a49, then `demo_playback_start` 004b8119 - load `<mission>.REC` from disk and enter state 2 |
| `RECP` | the same restart/menu helpers, then `demo_playback_validate` 004b809e - replay the existing in-memory recording in state 2 |
| `REVP` | the same restart/menu helpers, then the state-6 entry at 004b80f6 - play the existing in-memory recording with live camera control |
| `RECW` | write the in-memory recording through 004b8183 |
| `TAKE` | invoke takeover 004b81aa |

`demo_playback_start` 004b8119 loads the .REC file, end pointer = size-8,
state 2; `demo_playback_validate` 004b809e rejects a recorded initial camera
byte > 0x17 ("Corrupted Demo File") - 24 camera modes exist. In playback
(states with bit 2 set) FUN_004acd26 copies the recorded acd18/acd1c over
the live inputs at each input generation and steps the read offset by 9.
Camera handling depends on bit 4 of the state:

- state 2 (RECP/RECL): recorded camera byte is force-installed into
  DAT_00412641 - views replay exactly as flown;
- state 6 (REVP, "playback w/no views" / Mission Playback): the live camera
  mode is instead written INTO the buffer frame - the viewer flies the
  camera freely during playback, and the in-memory recording absorbs the
  new camera work (it can then be saved with RECW).

DAT_00449b41 is maintained as a playback/pause status byte. At end of
buffer playback the mission exits toward the menu flow (DAT_004be7f5=2).
The `>BRIEFING` MNU record ("BACK NEXT 1X 2X") is the replay transport
control set.

### 7.4 Takeover (TAKE / Alt+T family) - demo_record_toggle 004b81aa

Single-player + playback active: playback stops and the state converts to
record mode 1 with the write offset set to the current read offset - the
recording is TRUNCATED at the takeover point and live input is appended
from there, producing a seamless edited demo. Weapon/camera control bits
are restored out of the recorded frame at the cut point (+5/+6 masks
0x70/0xc0/7) so there is no control discontinuity. Takeover at frame 0 is
equivalent to a fresh recording. During playback the camera remains fully
controllable, which is the camera-system spec's Alt+T reference: the
takeover key itself is a mission-input key handled in the same key loop,
distinct from camera cycling. Scoring/career writes are suppressed for any
run that went through playback (DAT_004be5fc gate in §5.3) - a recording
can never mint career progress.

## 8. Menu-input encoding notes

The input queue (`input_key_down_enqueue` 004c261a, dequeue 004c26dd, 32
entries at DAT_004c2520) packs events with modifier bits; the menu core
FUN_00458911 dispatches on the low byte: 'v'/0xf/0x10f etc. navigate
columns/rows, 0x210 is a click, byte 1 = ESC (returns 0x5f455343), the
menu letter activation produces the item token. In-mission keys are partly
scancode-based: digits 1-3 arrive as 2/3/4, and the byte values 0x3b-0x44,
0x57, 0x58 are exactly the F1-F12 scancodes - F1-F12 select camera modes
0-11 directly (DAT_00412641 is the camera-mode byte, DAT_004b44a8=1 the
view-change flag), and with the modifier bits 0x600 set the index is offset
by +0xc, reaching modes 12-23 - the full 24-entry camera mode table, which
is also why demo validation rejects camera bytes above 0x17. Weapon selection
proper is the ZXCVBN/[ ] binding set documented in the in-game `>IGST`
key-reference page, which ships inside WC3.MNU itself and is the
authoritative user keymap. Exact bit layout of the packed key event is an
open decode item.

## 9. Open items

- No separate loadout weight rule is evidenced in the control path decoded
  so far; the hardpoint constraint is the 6-internal/8-EFAMS slot mechanism
  in §4.3. Any additional station-specific artwork or weight behavior would
  need separate oracle evidence.
- .JIM class-byte meanings beyond the observed player/waypoint/objective
  classes (01, 7f, 03, 05, 06, 07, 08, 09, 12, 13, 14 hexadecimal); caption
  precedence is resolved in §4.2.
- Whether cloud/feet conversions and detail variables (C/D/E/N/O) feed the
  renderer exactly as their labels claim - mostly verified elsewhere, but
  the menu variable indices should be pinned when the render decode lands.
- The packed key-event bit layout and the mouse-button activation channel
  (0x210 path) detail.
- Multiplayer mission-vote flow is documented in multiplayer-protocol.md;
  the lobby token exchange (mission unanimous-vote, 'M' byte shortcut) is
  in nw_lobby_main 0040ed45.
