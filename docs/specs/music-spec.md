# Music system specification

Comanche Gold uses two distinct music paths:

1. **Frontend/menu music**: digitized stereo WAV pairs played through the
   same software/DirectSound sample path as sound effects.
2. **Mission/credits music**: Standard MIDI files driven adaptively through
   the Win32 multimedia MIDI-stream API.

The MIDI path is not DirectMusic, MCI, an internal FM synthesizer, or a custom
sample-based synth. The original executable delegates synthesis to the
operating-system MIDI output device. A reimplementation should instead render
the MIDI events through its own soundfont synthesizer and mix the resulting PCM
with sound effects internally.

## Assets

### Archive population

`CGOLD.PFF` contains 101 `.MID` files and 16 plaintext `.MPL` files. Playlist
letters are `A B C D E N Q R S T U V W X Y` plus `CREDITS.MPL`; the complete
archive census is reproduced below.

Known music naming families:

- `G<letter><mood>.MID` generic/theater sets, e.g. `GAPAD.MID`,
  `GAFLIGHT.MID`, `GACOMBAT.MID`
- mood names observed: `PAD`, `FLIGHT`, `COMBAT`, `DIRE`, `SCARY`, `LWIN`
- ending/shared tracks: `GWIN`, `GLOSE`
- campaign-specific prefixes: `HH*`, `TT*`, `DT*`
- credits playlist entries

`INTROL.WAV`, `INTROR.WAV`, `LOOPL.WAV`, `LOOPR.WAV` form the digitized
frontend introduction/loop set; `L`/`R` are the stereo halves.

### .MID format

`.MID` files are Standard MIDI Files. The oracle parser validates `MThd`
magic, big-endian header length/format/track count/division, and `MTrk`
chunk magic/lengths. The loader stores all tracks, then merges events by
absolute tick time. Supports running status, channel voice events,
meta-event 0x51 tempo (exactly three data bytes), end-of-track, and F0/F7
sysex packets. Other meta events are consumed but not emitted. The tempo map
carries a default 500000 µs/quarter record at tick zero whenever the file has
no tempo event or its first tempo event occurs after tick zero; an explicit
tick-zero tempo replaces that initial value. Starting at nonzero tick
reconstructs state by scanning prior events - all 120 controllers per
channel plus program numbers are re-emitted; pitch bend/channel
pressure/active notes are not reconstructed.

References: load 004d94c0; MThd/MTrk parse 004d9cb0; merged event reader
004da080; stream emission 004d9660; controller/program reconstruction
004d9a00.

### MIDI cue events and channel masking

Controller 63 (0x3f) is an internal sequencer cue rather than an intended
musical control. Stream conversion writes the event, or its masked-channel
replacement, as the final event of the current buffer and then returns cue
status 0xd, marking a musical transition point. The active playlist row
carries a 16-bit channel mask in which bit
`1 << channel` disables the corresponding MIDI channel. Masked channels'
events are replaced with inert controller-62-zero events (`B0 3E 00`),
preserving timing while neutralizing the channel. Cue recognition still uses
the original unmasked event after that substitution, so a controller-63 cue
on a masked channel remains a transition boundary even though the cue itself
is not audible output.

### .MPL text format

Plaintext mission-lexer format: CRLF, `;` comments, spaces/commas separate
fields, `<` terminates sections, filenames 8.3-significant.

```text
;midi play list
<midifile>,<slot>
...
<
<row 0 integer pairs>
<
...rows 1..7...
<
```

First section loads MIDI files into numeric music slots (the integer is a
slot index, NOT a music state - an earlier inventory note `<file>,<state>` is
contradicted by the executable decode). 64 music-slot pointers, each owning
a 0x4c-byte stream context. Then exactly eight rows, each sixteen pairs of
32-bit ints (0x80 bytes). Row memory layout: +0x00 entry count, +0x04 loop
restart index (−1 disables looping), +0x08 initial MIDI slot index, +0x0c
initial channel-disable mask, +0x10 onward continuation sequence entries.
Exact continuation semantics are defined by Windows callback 004d92c0 in the
dedicated section below.

Runtime row blocks at 0x80-byte intervals, numbered here by semantic use
(the parse order swaps the dire and little-win blocks):

| row | address | use |
|---:|---|---|
| 0 | 0040e38c | startup/pad lead-in |
| 1 | 0040e40c | normal flight |
| 2 | 0040e48c | combat |
| 3 | 0040e58c | little-win transition after player-caused kills |
| 4 | 0040e50c | low-health/dire combat |
| 5 | 0040e60c | alert/suspense |
| 6 | 0040e68c | mission lose |
| 7 | 0040e70c | mission win |

Parser references: mission-selected MPL parse 0040e96c; explicit/CREDITS
parse 0040e97d; MIDI load into slot 004d7e80.

## Playlist selection

Mission header `Music` field: first significant character stored in
DAT_00436220 with aliases `0`→`D`, `1`→`N`. Mission loading patches that
character over the template `A.MPL` - music field `D` loads `D.MPL`. Credits
explicitly load CREDITS.MPL and start row 0.

## MIDI output device behavior in the oracle

Up to 64 MIDI stream contexts, four normal stream buffers plus 0x40 MIDIHDR
each; each normal data payload is exactly 0x400 bytes. A separate
controller-state reconstruction header starts as one 0x1000-byte allocation
and subtracts its inline 0x40-byte MIDIHDR, leaving 0xfc0 data bytes. Device
enumeration via midiOutGetNumDevs/midiOutGetDevCapsA; categories: FM synth
1, mapper 2, MIDI port 3, SQ synth 4, generic synth 5. Fallback prefers
mapper, then generic synth, then FM synth. Playback uses midiStreamOpen with
callback 004d92c0 CALLBACK_FUNCTION, MIDISTRMPROP_TIMEDIV,
midiOutPrepareHeader, midiStreamOut.

Ordinary stream events occupy 12 bytes. Emission tests for at least 16 free
bytes before writing the next event, so a normal buffer can contain 85
events (the final write leaves only four bytes) while the initial 0xfc0
state buffer can contain 335 events after it is recycled into the normal
completion/refill pipeline. The initial state header itself reconstructs
controller/program state up to the restart horizon; at a zero restart it is
normally empty and completes immediately when playback starts.

This layer is Windows-dependent. The reimplementation replaces it with: SMF
parsing, soundfont synthesizer voice pool, sequencer preserving merged-track
timing/tempo/channel masking/controller-63 cues/looping/row transitions, PCM
mixed into the same output graph as sound effects. The SoundFont path is
configurable and discovery-based; no instrument bank is distributed.

## Per-slot stream states

Context +0x10: 0 empty, 1 loaded/stopped, 2 preparing, 3 prepared/ready,
4 playing, 5 paused, 6 stopping, 7 resetting. music_playlist_start starts
row 0 then appends row 1 - in normal startup row 0 is a one-shot lead-in
because queued row 1 preempts row 0's nominal loop.

## Playlist queue API

`004d82f0(row, flags)`: if nothing playing/paused, starts immediately
(004d8480); if active and bit 31 of flags clear, appends to pending queue;
if bit 31 set, discards and replaces the queue. Low 31 bits are the
transition mode - game uses 2 (0x80000002) for adaptive changes, 0 for
simple append. `004d8400` pops the next queued row when the callback reaches
end-of-track, or reaches a controller-63 cue in transition mode 2.

The transition mode is not stored per queued row. `004d82f0` writes the low
31 flag bits to the single global `DAT_004e7e70` before either immediate
activation or queue insertion; queue nodes contain only a row pointer and a
next pointer. In multi-row insertion sequences the last call therefore
controls the transition mode of the currently sounding row. Immediate
activation through `004d8480` tears down the entire pending queue, while
queue-pop activation through `004d8400` removes only the head and preserves
the remainder - the distinction that permits chained rows such as
little-win followed by flight.

## Adaptive mission state machine

`music_state_update` 0040e7d6, state cached in DAT_0040e378:

```text
if mission_lose_flag or player_hp <= 0:  state 3  # lose row 6
else if mission_win_flag:                state 4  # win row 7
else if player_hp > 0:
    if combat_timer != 0:
        if (player_hp*3)>>1 < initial_hp: state 5  # dire row 4
        else:                             state 2  # combat row 2
    else if alert_timer != 0:             state 6  # alert row 5
    else:                                 state 1  # flight row 1
```

Low-health = HP below two thirds of initial. alert_timer DAT_00460d38 is set
to 300 by the ownship periodic scan described below when that scan selects
an object with flag bit 0x20; both timers decrement once per sim tick (300
ticks = 5s at 60Hz). combat_timer DAT_00460d34 is set to 420 by the AI
threat-acquisition path described below. Fatal damage whose recorded
attacker owner is the local-player object sets DAT_00462c19: when the
next target is normal flight or alert, row 3 queues first then the target
row - a short success transition matching the LWIN asset family, not
inserted when entering combat/dire. State changes use
queue_replace(row, transition=2). The little-win chain is the deliberate
exception: the state machine calls `FUN_004d82f0(0x40e58c,0x80000002)` and
then `FUN_004d82f0(target_row,0)`. Because transition mode is one global
rather than per-node data, the second mode-0 call suppresses cue-based
early takeover for the little-win insert; row 3 starts at the current row's
mode-0 end-of-track queue opportunity and, after row 3 activates, the
preserved target row follows at row 3's end.

## Where music plays

- Frontend menus, preflight map-overview, loadout: the digitized intro/menu
  loop via intro_music_load 0040e232 - INTROL/INTROR/LOOPL/LOOPR.WAV, left
  pan 0x40 right pan 0xc0, volume byte DAT_0040e22a[DAT_00412652]
  (menu-music volume index, initial 3). The pre-launch soundtrack is this
  WAV loop, NOT mission MIDI. Mission setup stops MIDI, resets samples,
  restarts the digitized loop for preflight.
- Mission simulation: mission-selected MPL parsed; object init starts row 0
  and queues row 1; music_state_update takes over.
- Credits: stop stream, parse CREDITS.MPL, start row 0, shut down on exit.
- In-mission escape menu does not unload the playlist; main-menu path stops
  MIDI and restarts frontend WAV loop.
- Window focus loss pauses MIDI stream; reactivation restarts if volume
  nonzero.

## Volume and interaction with effects/voice

The shared volume-update routine at 0040ca10 zero-extends the in-game music
byte M and digitized-sound byte G, shifts each left by 13 (`setting ×
0x2000`), and caches the two results. M is sent to the Windows mixer synth
line; zero pauses and nonzero resumes. G is sent to the digitized-output
mixer line, whose setter clamps the value to `0..0xffff`. Both are therefore
linear operating-system line volumes applied after the game's software
mixing, not packed per-voice control bytes. Reimplementation: M is internal
gain on the soundfont music bus, with zero pausing the music sink and a
nonzero value resuming it; G is the post-chain master scalar on the
sfx/voice bus.

Digitized sound effects otherwise use the separate 16-voice software mixer;
MIDI music consumes none of those voices. Positional voice volume bytes are
inputs to that software mixer's control-word amplitude chain. Host-only
source-category trims must therefore scale those control bytes before the
pan multiply so they preserve oracle integer truncation/rounding; they are
not oracle preferences and are distinct from the persisted G master.
Frontend WAV music does use sample voices but is started through direct
voice-control calls with independent menu-music volume. No oracle mechanism
ducks music under voice - no priority relationship exists. Reimplementation
buses:

```text
soundfont music bus -> in-game music gain -> final mix
menu WAV music bus  -> menu music gain    -> final mix
sfx/voice bus       -> sound gain         -> final mix
```

## Sound-bank policy and Windows 98 synthesis profile

No DLS or SF2 instrument bank is distributed with the reimplementation. An
explicit `[audio] soundbank` path (or the legacy `[audio] soundfont` spelling)
may name either an SF2 or a DLS file. Without an explicit path, discovery
prefers SF2 candidates and then falls back to operating-system DLS data in
place: Microsoft's `gm.dls` on Windows and Apple's `gs_instruments.dls` when
present on macOS. This policy provides music on those platforms without
redistributing copyrighted instrument data while preserving user-supplied SF2
as the preferred path.

The SF2 backend is rustysynth. The DLS fallback is fluidsynth-rs. Both are
configured with a Windows 98 Microsoft GS Wavetable-inspired profile rather
than a modern effects-enabled playback profile:

- 22,050 Hz synthesis, matching the legacy Microsoft software synthesizer and
  nearly all waveforms in the Roland-derived bank
- 32-voice maximum polyphony
- linear sample interpolation
- no reverb, chorus, or output limiter processing

Consequently, CC91/CC93 effect-send events in the game MIDI files do not
produce audible reverb or chorus in this profile. That matches the useful
first-order behavior of the legacy Microsoft synthesizer even though those
controller events remain present in the stream.

Neither backend is exact Microsoft synthesizer emulation. rustysynth discards
SoundFont modulator lists, so even an accurate DLS-to-SF2 conversion cannot
reproduce controller-dependent articulation such as modulation-wheel-scaled
vibrato through that backend. Static instrument selection, envelopes, tuning,
panning, volume, expression, and pitch bend are nevertheless preserved by the
SF2 model. The settings profile is still worthwhile because it removes major
behavioral differences that are unrelated to bank conversion: output rate,
polyphony, and effects.

The fluidsynth-rs DLS fallback is a convenience approximation, not the closer
oracle target. It converts DLS data into an SF2-like internal model. Its
conversion does not faithfully preserve instrument-level articulation,
shared-sample region tuning, or every dynamic modulation route important to
Microsoft's bank. It is nevertheless permissively licensed, pure Rust, able
to load the real Windows system bank, and validated to accept the stock
Comanche MIDI files and render audible music. Those properties make it useful
as a better-than-silence fallback while keeping the implementation scope
bounded.

`oxideav-midi` is unsuitable as a backend in its published form. It
interprets the DLS `wsmp` gain field at the wrong scale, rendering most real
`gm.dls` instruments effectively silently, and it does not implement
bank-aware drum selection: channel-10 standard percussion can resolve to the
melodic program-0 piano instrument. Native FluidSynth supports DLS upstream,
but it is undesirable as the default here because it introduces a native
dependency and Rust-binding/packaging burden that the pure-Rust engine
otherwise avoids.

## Rust engine implementation notes

The engine binds the logical MPL row sequencer to a backend-neutral synthesis
core. rustysynth 1.3.8 serves SF2 banks and fluidsynth-rs 0.1.0 serves DLS
banks. MIDI members are read from the asset stack, scheduled through the
selected backend, and streamed continuously by a custom stereo rodio source
on an independent music sink. Backend loop mode is never used: natural
end-of-sequence notifications call the mission sequencer's `end_of_track()`,
so row continuation, looping, and queue preemption remain owned by the
byte-decoded playlist state machine. A monotonic activation generation makes
same-slot loop restarts observable by the synthesis driver.

The music activation record carries the MPL channel-disable mask, but the
mask is not applied to synthesized channels. Every shipped stock
playlist uses mask zero for every row, so stock music is not altered by
that limitation.

Controller-63 cue, stream-frontier, and end-of-track times are generated by
the parallel SMF timing parser in `midi_music.rs`; the render source reports
those positions back to the logical MPL sequencer. The parser models the
oracle stream-buffer pipeline rather than treating audible cue playback as
the transition decision point: controller-63 recognition occurs when an
older completed buffer observes the cue flag, while takeover is delayed
until the cue-terminated stream drains. Cues whose recognition frontier has
already passed before their row enters the queue are permanently missed.
The active synthesis backend still receives controller 63 as a normal
control-change message, but neither backend gives decimal controller 63
(`0x3f`) a recognized musical meaning in practice. Physical event handling is
quantized only by the small render block and the audio-callback host
synchronization point, so Pause/Break simulation freezing does not prevent
row continuation while music remains audible.

## Implementation requirements

1. Plaintext .MPL parser: mission lexer, two-part layout - MIDI load list
   then eight sixteen-pair rows. Filename-to-slot, not state.
2. SMF parse, merged tracks by absolute ticks, running status, tempo events.
3. Controller-63 transition cues suppressed from synthesis.
4. Channel-disable mask as event filter.
5. Row queueing, transition mode 2, row 0 → row 1 startup, six-state
   adaptive controller exactly as above.
6. Frontend WAV intro/loop path independent of MIDI.
7. Independent music/menu/sfx gain buses; no voice ducking.
8. Implement callback 004d92c0 row looping/continuation semantics exactly as
   specified below.

## MIDI callback 004d92c0 and exact row sequencing

`004d92c0` is the Windows `midiStreamOpen` callback. It acts only on
`MOM_DONE` (`0x3c9`); other callback messages return immediately. `dwParam1`
is the completed `MIDIHDR`; `MIDIHDR.dwUser` points back to the 0x4c-byte
music-slot context.

Buffer completion behavior:

1. The context's outstanding-buffer count at `+0x3c` is decremented.
2. In reset state 7 the completed header is retired to the free-header chain
   at context `+0x30`; the spare header at context `+0x34` is not chained.
3. In normal playback the same header is refilled by stream-emission function
   `004d9660` and resubmitted with `midiStreamOut`. The emission result is:
   - `0`: buffer filled without a terminator;
   - `0xb`: end-of-track reached, setting context flag bit `0x1`;
   - `0xd`: controller-63 cue reached, setting context flag bit `0x8`;
   - anything else: error, forcing context state 6 (stopping).
4. Controller 63 is emitted as the final event of the buffer being filled and
   stops further filling. Because normal buffers are prefilled ahead of
   audible playback, cue flag `0x8` can therefore be set seconds before the
   cue is heard.
5. When a completed buffer observes cue flag `0x8`, the flag is cleared. If
   transition mode is 2 and the row queue is nonempty, end-of-track flag `0x1`
   is also set. That completion is the cue-recognition frontier, not the
   audible cue itself: the already queued cue-terminated buffer remains in the
   Windows stream, no further buffers are emitted behind it, and row
   advancement occurs only after the outstanding stream drains. If the queue
   is empty or the transition mode is not 2 at the recognition frontier, the
   cue is permanently missed even if it has not yet become audible.
6. While end-of-track is not set and state is not stopping, the refilled
   buffer is queued again. When end-of-track or stopping is set, the buffer is
   instead unprepared and retired.
7. Only after the outstanding-buffer count reaches zero does the callback close
   the stream, clear the stream handle, restore context state 1, clear stop
   flag `0x4`, and perform row advancement. A stop requested in state 6 does
   not advance the row.

The row format is:

```text
row+0x00  entry_count      first control integer
row+0x04  loop_index       second control integer; -1 means no loop
row+0x08  slot[0]
row+0x0c  channel_mask[0]
row+0x10  slot[1]
row+0x14  channel_mask[1]
...up to the row's 0x80-byte sixteen-pair allocation
```

Thus control pair 0 is followed by at most 15 slot/mask pairs in the fixed row
storage. Activating a row sets continuation index `DAT_004e7e6c` to zero,
uses slot/mask pair 0, records whether `loop_index != -1`, and resets the
transition mode to zero.

At natural end-of-track, the callback performs this exact selection:

```text
if transition_mode == 1 or transition_mode == 2:
    pop_next_queued_row()
else:
    continuation_index += 1
    if continuation_index < entry_count:        # unsigned comparison in oracle
        continue_current_row(continuation_index)
    elif transition_mode == 0 and queue_nonempty:
        pop_next_queued_row()
    elif loop_index != -1:
        continue_current_row(loop_index)
    else:
        stop_music()
```

`continue_current_row(i)` copies `slot[i]` into active slot `DAT_004e7e68`
and `channel_mask[i]` into `DAT_004e7e74`, then calls `004d8200` to prepare
and restart that slot. `pop_next_queued_row()` removes the queue head, starts
its pair 0, resets the continuation index and transition mode to zero, and
uses that row's loop control thereafter.

In transition mode 0 the queue test occurs after all row entries but before
the loop test. This is central to startup: row 0's control pair is normally
`1,0`, so it would loop if nothing were queued, but mission startup always
appends row 1. When row 0 first ends, the queued flight row therefore
preempts the pad loop. In transition modes 1 and 2 the queue instead wins
immediately at end-of-track and natural continuation/looping is bypassed.
Mode 2 additionally permits the takeover to happen early at controller 63.

Loop integer examples: `(1,0)` repeats entry 0 indefinitely; `(2,1)` plays
entry 0 once and then loops entry 1; `(2,-1)` plays entry 0 then entry 1 and
stops; `(1,-1)` plays entry 0 once and stops.

## Combat timer setter

Byte-reference census of the executable shows one positive initializing write
to `DAT_00460d34` besides mission reset and the per-tick decrement:

```text
0045039a: mov dword [00460d34], 0x1a4
```

`0x1a4` is 420 ticks, seven seconds at the nominal 60 Hz simulation rate.

The write is in the weighted threat-acquisition helper beginning at
`004502d6` (with weight-table entry variants at `004502ec` and `00450302`).
The helper invokes `target_scan_threat_weighted` (`00450127`) for observer
object `edi`. On a successful scan, if the best threat is the observer's
previously current target, the helper promotes the second-best threat when
one exists. It then writes the selected threat as the observer target and
sets the same unit/relational visibility bits as the other target scans. If
the selected threat object index is in the unsigned range 0–9, it writes 420
to `DAT_00460d34`. This write occurs before the helper's subsequent test of
observer control bit `0x8`; when that bit causes target acquisition to be
rejected and the target slots to be cleared, the combat timer write has
already happened.

Object slots 0–9 are the special aircraft range (player, wingmen, and other
special aircraft) that owns target memory. Combat music is therefore not
directly triggered by damage or weapon fire. It is triggered when this AI
threat-acquisition path selects a low-slot special aircraft as a threat; the
combat state then persists for seven seconds unless refreshed by another
such acquisition. The direct byte references to the timer are otherwise the
mission-reset zero write, the music-state read, and the once-per-tick
decrement.

The nearby alert timer is distinct: `DAT_00460d38` is set to 300 by the
ownship periodic scan at `004aadb0`, not by enemy AI target acquisition.
That scan runs on the player object every 256 ownship ticks, uses zero scan
bonuses, temporarily uses the weighted scan machinery, restores the player's
previous target lane afterward, and writes the alert timer when the selected
object has flag `0x20`.

## CGOLD.PFF music census

`CGOLD.PFF` contains exactly 101 `.MID` files and 16 `.MPL` files. The tables
below preserve archive enumeration order.

Binary census facts across all 101 `.MID` members:

- 85 are SMF format 0 with one track; 16 are SMF format 1 multi-track files.
  Every format-1 file is in a `DT*` or `TT*` family.
- Divisions are only positive ticks-per-quarter values 240 and 480; no stock
  music member uses SMPTE time division.
- No stock music member contains an F0/F7 sysex event.
- 73 members contain at least one controller-63 cue. In stock files cues are
  authored only on MIDI channels 0 and 9. Every filename containing `PAD`
  is cueless, so pad lead-ins cannot be cut short by a cue and hand off at
  their natural end-of-track.

### .MPL census

| playlist | bytes |
|---|---:|
| A.MPL | 1140 |
| B.MPL | 1140 |
| C.MPL | 1140 |
| D.MPL | 1140 |
| E.MPL | 1140 |
| N.MPL | 1140 |
| CREDITS.MPL | 710 |
| S.MPL | 1217 |
| R.MPL | 1184 |
| Y.MPL | 1254 |
| W.MPL | 1246 |
| X.MPL | 1255 |
| Q.MPL | 1219 |
| U.MPL | 1233 |
| T.MPL | 1244 |
| V.MPL | 1225 |

### .MID census

| file | bytes |
|---|---:|
| GAPAD.MID | 5020 |
| GDPAD.MID | 2577 |
| GNPAD.MID | 8063 |
| GBPAD.MID | 1672 |
| GCPAD.MID | 5889 |
| GEPAD.MID | 4129 |
| GAFLIGHT.MID | 13690 |
| GDFLIGHT.MID | 30113 |
| GNFLIGHT.MID | 13851 |
| GBFLIGHT.MID | 35262 |
| GCFLIGHT.MID | 30203 |
| GEFLIGHT.MID | 19994 |
| GACOMBAT.MID | 27708 |
| GDCOMBAT.MID | 30689 |
| GNCOMBAT.MID | 28296 |
| GCCOMBAT.MID | 28214 |
| GBCOMBAT.MID | 27708 |
| GECOMBAT.MID | 28218 |
| GADIRE.MID | 5587 |
| GDDIRE.MID | 19766 |
| GNDIRE.MID | 12978 |
| GCDIRE.MID | 17656 |
| GBDIRE.MID | 5587 |
| GEDIRE.MID | 26198 |
| GALWIN.MID | 7517 |
| GDLWIN.MID | 11031 |
| GNLWIN.MID | 7876 |
| GCLWIN.MID | 29410 |
| GBLWIN.MID | 7517 |
| GELWIN.MID | 11525 |
| GASCARY.MID | 14544 |
| GDSCARY.MID | 19766 |
| GNSCARY.MID | 20631 |
| GCSCARY.MID | 29410 |
| GBSCARY.MID | 14544 |
| GESCARY.MID | 28764 |
| GLOSE.MID | 19766 |
| GWIN.MID | 26951 |
| HHWIN2.MID | 7402 |
| TTCOMBAT.MID | 14188 |
| HHDIRE.MID | 21715 |
| DTPAD.MID | 1152 |
| HHLWIN1.MID | 1963 |
| HHLWIN2.MID | 2917 |
| HHPAD1.MID | 2054 |
| HHCOMBAT.MID | 10863 |
| HHPAD2.MID | 1944 |
| HHSCARIN.MID | 1261 |
| TTWININT.MID | 5836 |
| HHSCARLP.MID | 14713 |
| HHWIN1.MID | 7079 |
| HHWIN3.MID | 12419 |
| TTPAD.MID | 2906 |
| DTCOMBAT.MID | 9684 |
| TTFLIGHT.MID | 30784 |
| DTDIRE.MID | 18902 |
| DTBATTLE.MID | 27301 |
| DTSCARY.MID | 5599 |
| DTFLIGHT.MID | 29950 |
| TTBATTLE.MID | 14271 |
| TTBATTL2.MID | 12013 |
| TTFLITE2.MID | 30800 |
| DTBATTL2.MID | 30295 |
| DTFLITE2.MID | 29953 |
| TTPADX.MID | 4007 |
| CREDITS.MID | 27026 |
| DTPADM.MID | 1015 |
| TTLILWIN.MID | 3614 |
| TTWINLP.MID | 9396 |
| DTCOMBT2.MID | 28137 |
| HHLOSE.MID | 4764 |
| HHFLY1.MID | 48281 |
| HHFLY3.MID | 47675 |
| TTCOMBT1.MID | 12098 |
| TTLOSELP.MID | 3178 |
| TTPADL.MID | 3742 |
| HHFLY2.MID | 36855 |
| TTLOSEIN.MID | 1395 |
| TTWININ.MID | 4507 |
| DTDIRE2.MID | 21815 |
| TTDIRE.MID | 7729 |
| DTSCARY2.MID | 5539 |
| DTLOSELP.MID | 13321 |
| DTLOSEIN.MID | 566 |
| DTPADL.MID | 1106 |
| DTDIRE1.MID | 19422 |
| TTPADM.MID | 2175 |
| TTPADS.MID | 2372 |
| TTSCARY.MID | 9293 |
| DTDIRE3.MID | 10119 |
| DTFLY1.MID | 29131 |
| DTWIN.MID | 10888 |
| DTLILWIN.MID | 3153 |
| DTPADS.MID | 968 |
| TTCOMBT2.MID | 12611 |
| TTFLY1.MID | 34682 |
| TTFLY2.MID | 34665 |
| DTCOMBT1.MID | 25315 |
| DTFLY2.MID | 29133 |
| DTSCARY1.MID | 4784 |
| HHSCARY.MID | 28155 |

## MPL playlist transcriptions

The row notation below is:

```text
(entry_count,loop_index): (slot,channel_mask), (slot,channel_mask), ...
```

Rows below are labeled by the semantic row numbers used by the adaptive state
machine: 0 pad, 1 flight, 2 combat, 3 little-win, 4 dire, 5 scary, 6 lose,
7 win. The file/parse order differs for the middle two sections: parse
section 3 is dire (stored at `0040e50c`, semantic row 4) and parse section 4
is little-win (stored at `0040e58c`, semantic row 3). Every shipped stock
playlist uses channel mask zero for every entry; no stock entry uses the
channel-disable feature. The control pair itself occupies pair 0 and is not
a musical entry.

### Generic theater playlists A, B, C, D, E, N

Load lists:

| playlist | file → slot assignments |
|---|---|
| A | GAPAD→1, GAFLIGHT→2, GACOMBAT→3, GADIRE→4, GALWIN→5, GASCARY→6, GLOSE→7, GWIN→8 |
| B | GBPAD→1, GBFLIGHT→2, GBCOMBAT→3, GBDIRE→4, GBLWIN→5, GBSCARY→6, GLOSE→7, GWIN→8 |
| C | GCPAD→1, GCFLIGHT→2, GCCOMBAT→3, GCDIRE→4, GCLWIN→5, GCSCARY→6, GLOSE→7, GWIN→8 |
| D | GDPAD→1, GDFLIGHT→2, GDCOMBAT→3, GDDIRE→4, GDLWIN→5, GDSCARY→6, GLOSE→7, GWIN→8 |
| E | GEPAD→1, GEFLIGHT→2, GECOMBAT→3, GEDIRE→4, GELWIN→5, GESCARY→6, GLOSE→7, GWIN→8 |
| N | GNPAD→1, GNFLIGHT→2, GNCOMBAT→3, GNDIRE→4, GNLWIN→5, GNSCARY→6, GLOSE→7, GWIN→8 |

All six generic playlists have the same integer rows:

| row | integer content |
|---:|---|
| 0 pad | `(1,0): (1,0)` |
| 1 flight | `(1,0): (2,0)` |
| 2 combat | `(1,0): (3,0)` |
| 3 little-win | `(1,0): (5,0)` |
| 4 dire | `(1,0): (4,0)` |
| 5 scary | `(1,0): (6,0)` |
| 6 lose | `(1,0): (7,0)` |
| 7 win | `(1,0): (8,0)` |

In file order the two middle generic sections are therefore pad, flight,
combat, dire `(1,0):(4,0)`, little-win `(1,0):(5,0)`, scary, lose, win.

### Dark Theme playlists Q, R, S

Load lists:

| playlist | file → slot assignments |
|---|---|
| Q | DTPADM→1, DTFLY1→2, DTCOMBAT→3, DTDIRE3→4, DTLILWIN→5, DTSCARY1→6, DTLOSEIN→7, DTLOSELP→8, DTWIN→9 |
| R | DTPADS→1, DTFLY1→2, DTCOMBT2→3, DTDIRE2→4, DTLILWIN→5, DTSCARY2→6, DTLOSEIN→7, DTLOSELP→8, DTWIN→9 |
| S | DTPADL→1, DTFLY2→2, DTCOMBAT→3, DTDIRE1→4, DTLILWIN→5, DTSCARY1→6, DTLOSEIN→7, DTLOSELP→8, DTWIN→9 |

All three have the same integer rows:

| row | integer content |
|---:|---|
| 0 pad | `(1,0): (1,0)` |
| 1 flight | `(1,0): (2,0)` |
| 2 combat | `(1,0): (3,0)` |
| 3 little-win | `(1,0): (5,0)` |
| 4 dire | `(1,0): (4,0)` |
| 5 scary | `(1,0): (6,0)` |
| 6 lose | `(2,1): (7,0), (8,0)` |
| 7 win | `(1,0): (9,0)` |

The lose row therefore plays the lose introduction once and then loops the
lose loop.

### House Hat playlists T, U, V

Load lists:

| playlist | file → slot assignments |
|---|---|
| T | HHPAD2→1, HHFLY1→2, HHFLY2→3, HHCOMBAT→4, HHDIRE→5, HHLWIN2→6, HHSCARY→7, HHLOSE→8, HHWIN1→9 |
| U | HHPAD1→1, HHFLY3→2, HHFLY1→3, HHCOMBAT→4, HHDIRE→5, HHLWIN2→6, HHSCARY→7, HHLOSE→8, HHWIN3→9 |
| V | HHPAD1→1, HHFLY2→2, HHFLY1→3, HHCOMBAT→4, HHDIRE→5, HHLWIN1→6, HHSCARY→7, HHLOSE→8, HHWIN2→9 |

Integer rows:

| row | T | U | V |
|---:|---|---|---|
| 0 pad | `(1,0): (1,0)` | `(1,0): (1,0)` | `(1,0): (1,0)` |
| 1 flight | `(2,1): (2,0), (3,0)` | `(2,1): (2,0), (3,0)` | `(1,0): (2,0)` |
| 2 combat | `(1,0): (4,0)` | `(1,0): (4,0)` | `(1,0): (4,0)` |
| 3 little-win | `(2,-1): (6,0), (3,0)` | `(2,-1): (6,0), (3,0)` | `(2,-1): (6,0), (3,0)` |
| 4 dire | `(1,0): (5,0)` | `(1,0): (5,0)` | `(1,0): (5,0)` |
| 5 scary | `(1,0): (7,0)` | `(1,0): (7,0)` | `(1,0): (7,0)` |
| 6 lose | `(1,0): (8,0)` | `(1,0): (8,0)` | `(1,0): (8,0)` |
| 7 win | `(2,1): (9,0), (3,0)` | `(1,-1): (9,0)` | `(2,1): (9,0), (2,0)` |

In the House Hat little-win row, the little-win cue is followed once by the
flight partner in slot 3 and the row then ends. T and V use win introductions
followed by looping flight music rather than a dedicated win loop.

### Tritoner playlists W, X, Y

Load lists:

| playlist | file → slot assignments |
|---|---|
| W | TTPADM→1, TTFLY1→2, TTCOMBT1→3, TTDIRE→4, TTLILWIN→5, TTSCARY→6, TTLOSEIN→7, TTLOSELP→8, TTWININT→9, TTWINLP→10 |
| X | TTPADS→1, TTFLY2→2, TTCOMBT2→3, TTDIRE→4, TTLILWIN→5, TTSCARY→6, TTLOSEIN→7, TTLOSELP→8, TTWININT→9, TTWINLP→10 |
| Y | TTPADL→1, TTFLY1→2, TTCOMBT1→3, TTDIRE→4, TTLILWIN→5, TTSCARY→6, TTLOSEIN→7, TTLOSELP→8, TTWININT→9, TTWINLP→10 |

All three have the same integer rows:

| row | integer content |
|---:|---|
| 0 pad | `(1,0): (1,0)` |
| 1 flight | `(1,0): (2,0)` |
| 2 combat | `(1,0): (3,0)` |
| 3 little-win | `(1,0): (5,0)` |
| 4 dire | `(1,0): (4,0)` |
| 5 scary | `(1,0): (6,0)` |
| 6 lose | `(2,1): (7,0), (8,0)` |
| 7 win | `(2,1): (9,0), (10,0)` |

Thus both terminal rows have intro/loop structure: lose intro into lose loop,
win introduction into win loop.

### Credits playlist

`CREDITS.MPL` load list:

```text
CREDITS.MID→1, CREDITS.MID→2, CREDITS.MID→3, CREDITS.MID→4,
DTLILWIN.MID→5, DTSCARY.MID→6, DTLOSEIN.MID→7, DTLOSELP.MID→8,
DTWIN.MID→9
```

All eight rows are identical:

```text
(1,-1): (1,0)
```

Only slot 1 is used by the rows, so the credits sequence is a single finite
play of `CREDITS.MID`. Slots 2–4 duplicate the same MIDI file and slots 5–9
are loaded but not referenced by any credits row.

## Menu-music volume table

`DAT_0040e22a` is an eight-byte table indexed by menu-music volume setting
`DAT_00412652` (initial setting 3):

| index | hex | decimal |
|---:|---:|---:|
| 0 | 00 | 0 |
| 1 | 0e | 14 |
| 2 | 14 | 20 |
| 3 | 1f | 31 |
| 4 | 2d | 45 |
| 5 | 40 | 64 |
| 6 | 5a | 90 |
| 7 | 80 | 128 |

The selected byte is applied independently to the left and right frontend
WAV music voices; panning remains separate (`0x40` left, `0xc0` right). The
table is nonlinear.
