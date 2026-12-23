# Oracle audio capture points

How to capture the oracle's final mixed audio output for byte comparison
against the Rust mixer. Confidence tags: **[BYTES]** direct executable/config
bytes, **[DECOMP]** Ghidra-decompile control/data flow, **[INFER]**
interpretation, **[OPEN]** unresolved.

## 1. Architecture summary

Comanche Gold uses a **16-voice software mixer**. The oracle does not submit
individual game voices to DirectSound. It mixes all digitized sample voices in
software directly into one locked DirectSound circular buffer. Therefore there
is a single mixed-output capture point.

The best capture boundary is the `IDirectSoundBuffer::Unlock` handoff after
`aud_buffer_stream_fill` (`004d3490`) has filled the locked buffer. At that
instant:

- all software mixing for the buffer is complete;
- the memory is still locked and valid;
- the Unlock arguments identify both circular-buffer regions and exact byte
  lengths;
- the hit rate is buffer-cadence, not sample-cadence.

There is no intermediate final-mix buffer and no memcpy-like handoff. The
mixer writes samples directly into the DirectSound lock memory.

This capture covers the oracle's digitized SFX/voice/menu-WAV/KDV software
mix. It does not include MIDI/DirectMusic music, which uses a separate OS
music path, and it is before the Windows mixer line volume controlled by the
oracle's digitized-sound volume `G`.

## 2. Output format selection

`audio_output_open` is `00401536`:

```c
DAT_0040151d = 0xac44 >> (DAT_00401514 & 0x1f);
if (DAT_0041ba68 == 0) {
  // 8-bit mono path
  DAT_00401521 = 1;   // bytes per output frame / block alignment
  DAT_00401525 = 1;   // channels
} else {
  // 16-bit stereo path
  DAT_00401521 = 4;
  DAT_00401525 = 2;
}
```

| global | meaning |
|---|---|
| `DAT_00401514` | quality shift `q` |
| `DAT_0040151d` | output sample rate, `44100 >> q` |
| `DAT_00401521` | bytes per output frame / DirectSound block alignment |
| `DAT_00401525` | output channel count |

The WAVEFORMATEX construction in `004d31e0` confirms ordinary PCM: PCM tag 1,
channels, rate, `nAvgBytesPerSec = frame_bytes * rate`, bits per sample
`(frame_bytes << 3) / channels`, block align `frame_bytes`. For the stereo
mode the physical byte layout is left s16le then right s16le, repeating.
Channel reversal (`DAT_0041ba6c`) swaps mixer coefficients, not the physical
interleaving. Pan-table orientation: pan `0x40` is intended left, `0xc0`
intended right (see audio-assets-spec).

### Stock validation configuration: 22050 Hz stereo s16le

The executable fallback initialization in `004dc380` is:

```c
DAT_0041ba60 = 1;   // DirectSound auto/write-primary attempt
DAT_0041ba64 = 1;   // quality shift
DAT_0041ba68 = 1;   // 16-bit/stereo output path
DAT_0041ba6c = 0;   // no channel swap
```

The shipped retail configuration confirms the same values in both install and
CD copies: sound enabled in DirectSound-auto mode, quality 1 (22 kHz), 16-bit
depth, and no channel swap.

Therefore the normal oracle validation configuration is:

```text
quality shift q = 1
sample rate     = 44100 >> 1 = 22050 Hz (0x5622)
channels        = 2
sample format   = signed little-endian 16-bit PCM
frame layout    = L s16le, R s16le
bytes/frame     = 4
bytes/second    = 22050 * 4 = 88200
```

Quality shift zero and 44100 Hz are valid configuration values, but they are
not what the shipped `WSETUP.CFG` selects. A byte-comparison harness must
either read the runtime globals or explicitly verify that the oracle process
really is using the expected mode. Do not hardcode 44100 Hz for oracle truth
without evidence from the running process.

Runtime format reads:

```text
rate        = dword [0040151d]
frame_bytes = dword [00401521]
channels    = dword [00401525]
bits        = frame_bytes * 8 / channels
```

For the stock config these must be `22050, 4, 2, 16`.

## 3. Software-mixing architecture

### Voice pool and generated voice steppers

- `sound_play` `00401642` allocates among 16 software voices.
- `mixer_voice_patch` `00401ded` patches per-voice volume/pan multiplication
  directly into mixer code.
- `0040beb8` is the central mixer drain: sixteen explicit unrolled generated
  voice fragments spaced by `0x43c` (voice 0 `func_0x40e20141` … voice 15
  `func_0x40e23c89`). Before executing them the mixer patches branch/control
  words at `0040c060 + 0x3c * voice` based on the per-voice activity bytes
  `DAT_0040b76d+voice`.
- The position machine is nearest-neighbour input reads, no interpolation,
  carry-terminated sample playback.

### Final output write

At the end of each output frame `0040beb8` clamps two accumulators to
±`0x1fff` and writes a dword to the current output pointer:

```c
*extraout_EDX =
  CONCAT22((short)((uint)(iVar9 << 0x12) >> 0x10),
           (short)iVar10 << 2);
```

For the clamped range both channel words are effectively `accumulator << 2`,
so the s16 output range is approximately `-32764..32764` (consistent with the
amplitude chain in audio-assets-spec).

The exact mono 8-bit packing path remains **[OPEN]**, hidden by
self-modifying code around `uRam0040c42a`. The stock validation path is the
stereo s16 path, so this does not block capture.

### DirectSound is not the voice mixer

DirectSound buffer creation sites are only `aud_create_primary_buffer`
`004d31e0` and `aud_create_secondary_buffer` `004d3330`. `aud_service`
`004d3180` selects exactly one active streaming buffer object:

```c
if (DAT_004e7380 == 1) FUN_004d3490(DAT_004e7374);  // primary
if (DAT_004e7380 == 2) FUN_004d3490(DAT_004e7378);  // secondary
```

No per-voice DirectSound buffers exist. The oracle performs the final voice
mix in software; DirectSound receives one already-mixed stream. Buffer volume
zero, pan zero, and exact frequency are installed in `004d3330`. The correct
truth for validating the game mixer is the byte stream written into the lock
before Unlock.

## 4. DirectSound buffer geometry

### Circular size

`DAT_004e4030` is initialized to `0x8000` (32768 bytes) in both creation
paths. The secondary buffer descriptor uses flags `0xe8`
(DSBCAPS_CTRLFREQUENCY|CTRLPAN|CTRLVOLUME) with `dwBufferBytes = 0x8000`.

At stock 22050 Hz stereo s16le:

```text
capacity       = 32768 / 4 = 8192 frames
capacity time  = 8192 / 22050 ≈ 371.52 ms
```

### Streaming fill algorithm

`aud_buffer_stream_fill` `004d3490`:

1. `GetCurrentPosition` through buffer vtable offset `+0x10` into
   `DAT_004e98a0` / `DAT_004e987c`.
2. Computes signed circular distance between the oracle write cursor
   `DAT_004e98a4` and `DAT_004e98a0`.
3. Computes the desired fill:

```c
DAT_004e9878 = ((frame_bytes * rate) / 6 - signed_distance) & 0xfffffff0;
```

4. Suppresses small fills: proceeds only when
   `DAT_004e9878 >= (frame_bytes * rate) >> 7`; then Lock, mixer-fill first
   region, optionally mixer-fill wrapped second region, Unlock.

Target lead and minimum fill at stock format:

```text
bytes/sec B              = 88200
target lead before align = B / 6 = 14700 bytes
aligned target lead      = 14700 & ~15 = 14688 bytes
                         = 3672 stereo frames ≈ 166.53 ms
small-fill threshold     = B >> 7 = 689 bytes
fill alignment           = 16 bytes = 4 stereo frames
```

The oracle keeps roughly 167 ms of mixed audio ahead of the play cursor and
does not refill tiny slivers.

### Service cadence

There is no DirectSound callback. Audio is pumped from the Windows message
pump: `timeSetEvent(0x21 ms, …)` (33 ms period) increments `DAT_004e85a0` by
2 per tick; the message loop calls `aud_service` once when the counter
changes. Nominal service rate ≈ 30.3 Hz. At stock rate one 33 ms interval is
≈ 727.65 output frames, so steady-state fills are around 728 stereo frames
(≈ 2912 bytes, 16-byte quantized). Delayed message pumping produces larger
catch-up fills; the priming fill can approach the 14688-byte target lead.

## 5. Preferred capture mechanism: break on the active buffer's Unlock vtable entry

### Why this point

`IDirectSoundBuffer::Unlock(this, audio_ptr1, audio_bytes1, audio_ptr2,
audio_bytes2)` is vtable offset `+0x4c`. At Unlock entry the 32-bit stack
layout is:

```text
[esp+0x00] return address
[esp+0x04] IDirectSoundBuffer* this
[esp+0x08] audio_ptr1
[esp+0x0c] audio_bytes1
[esp+0x10] audio_ptr2
[esp+0x14] audio_bytes2
```

One hit captures both circular regions; no per-sample or per-frame
breakpoints are needed.

The oracle's COM vtable offsets in use: `+0x10` GetCurrentPosition, `+0x2c`
Lock, `+0x30` Play, `+0x38` SetFormat, `+0x3c` SetVolume, `+0x40` SetPan,
`+0x44` SetFrequency, `+0x48` Stop, `+0x4c` Unlock, `+0x50` Restore.

### Resolving the dynamic Unlock implementation address

After audio initialization:

```python
mode = read_u32(0x004e7380)      # 1 primary, 2 secondary
obj_addr = 0x004e7374 if mode == 1 else 0x004e7378
bufobj = read_u32(obj_addr)
vtable = read_u32(bufobj)
unlock_va = read_u32(vtable + 0x4c)
```

Install a real breakpoint at `unlock_va`. On each hit, accept only when both
filters pass:

```text
read_u32(esp+4) == bufobj
0x004d3490 <= read_u32(esp) < 0x004d3600
```

The second filter excludes the initial zero-fill Unlock in
`aud_create_secondary_buffer` and unrelated uses of the same COM method.

Then read:

```python
ptr1 = read_u32(esp + 0x08); len1 = read_u32(esp + 0x0c)
ptr2 = read_u32(esp + 0x10); len2 = read_u32(esp + 0x14)
```

Capture `len1` bytes at `ptr1`, then `len2` bytes at `ptr2` if `ptr2` is
nonzero, chunked at 4096 bytes per read. Append region 1 followed by region 2
to the output stream - do not reorder by raw memory address; the API has
already represented circular wrap order correctly as region1 then region2.

### Metadata to record per accepted hit

```text
sequence number
return address
buffer object pointer
mode DAT_004e7380
timer counter DAT_004e85a0
play-position global DAT_004e98a0
write-position global DAT_004e987c
oracle write cursor DAT_004e98a4
requested fill length DAT_004e9878
ptr1,len1,sha256(region1)
ptr2,len2,sha256(region2)
rate/frame_bytes/channels/bits from 0040151d/21/25
```

Useful invariants: `len1`/`len2` multiples of `frame_bytes`;
`len1 + len2` normally equals `DAT_004e9878`; `DAT_004e9878` 16-byte aligned.
Treat any audio restart (`aud_restart` `004d3600`), audio initialization
(`aud_init` `004d3000`), or format/mode change as a new capture stream.
Mission playback activation reopens audio through the output-open path and
reaches `aud_init` before the first mission-stream fill; the write cursor is
reset to zero at that boundary. Bytes written before the boundary belong to
menu/startup audio and must not be concatenated into the mission PCM stream.
The live capture therefore hooks `aud_init`, truncates the PCM artifact to
the final stream generation, and validates circular-cursor continuity within
that generation.

### Debugger automation caveat

The existing `oracle_native_replay.py` event loop treats any unexpected pause
as incidental and resumes it. A capture implementation must distinguish the
Unlock breakpoint before that generic recovery path, read memory while the
process is stopped, and only then resume. At stock cadence there are roughly
30 accepted hits per second, typically around 3 KiB each - far below
mixer-inner-loop frequency but still requiring oracle-vs-oracle
terminal-state validation under the project trust gates.

## 6. Fallback capture mechanism: wrapper-entry plus dynamic return breakpoint

If vtable-method breakpoints are impractical, use the mixer-fill wrapper
`0040beb0` (8 bytes; `param_1@ECX` = lock-memory pointer, `param_2@EDX` =
byte length). At entry `[esp]` is the return address inside
`aud_buffer_stream_fill`. Procedure: break at entry, save ECX/EDX/metadata,
set a temporary breakpoint at the return address, resume; when the return
breakpoint hits, mixing for that region is complete - read the saved
pointer/count, delete the temporary breakpoint, resume. Two possible calls
per fill when the circular lock wraps; capture in hit order. More invasive
than the Unlock method - prefer Unlock.

## 7. Static oracle addresses

| address | meaning |
|---|---|
| `00401536` | `audio_output_open` |
| `00401b38` | `mixer_rate_init` |
| `00401642` | `sound_play`, 16-voice allocator |
| `00401ded` | `mixer_voice_patch` |
| `0040beb0` | mixer fill wrapper; ECX ptr, EDX len |
| `0040beb8` | software mixer drain |
| `0040c060 + 0x3c*n` | per-voice SMC control locations |
| `0040c42a` | mono/stereo SMC patch location |
| `0040c59d` | sample-chain transition tail |
| `004d3000` | `aud_init` |
| `004d3180` | `aud_service` |
| `004d31e0` | `aud_create_primary_buffer` |
| `004d3330` | `aud_create_secondary_buffer` |
| `004d3490` | `aud_buffer_stream_fill`, Lock/mix/Unlock handoff |
| `004d3600` | `aud_restart` |

Important globals:

| address | meaning |
|---|---|
| `00401514` | quality shift |
| `0040151d` | output sample rate |
| `00401521` | output frame bytes / block align |
| `00401525` | output channels |
| `0041ba60` | configured DirectSound mode |
| `0041ba64` | configured quality shift |
| `0041ba68` | output format selector |
| `0041ba6c` | stereo reverse flag |
| `004e7370` | IDirectSound object |
| `004e7374` | primary IDirectSoundBuffer object |
| `004e7378` | secondary IDirectSoundBuffer object |
| `004e7380` | active mode: 1 primary, 2 secondary |
| `004e4030` | circular byte size, normally `0x8000` |
| `004e9878` | requested bytes for current fill |
| `004e9880` | current lock-region pointer global |
| `004e9874` | current lock-region length global |
| `004e98a4` | oracle circular write cursor |
| `004e98a0` | position output used in distance calculation, probably play cursor |
| `004e987c` | other GetCurrentPosition output, probably write cursor |

## 8. Exact intra-function call sites (byte-harvested)

From capstone disassembly of `004d3490..004d35f7`:

| address | instruction | meaning |
|---|---|---|
| `004d34a7` / `004d34c0` | `call dword ptr [reg + 0x10]` | GetCurrentPosition (retry after `aud_restart`) |
| `004d3534` / `004d356a` | `call dword ptr [reg + 0x2c]` | Lock (retry after Restore on `0x88780096` buffer-lost) |
| `004d3585` | `call 0x40beb0` | first-region mixer fill; return `004d358a` |
| `004d35b6` | `call 0x40beb0` | second/wrap-region mixer fill; return `004d35bb` |
| `004d35ed` | `call dword ptr [edx + 0x4c]` | Unlock - the preferred capture hook site inside the oracle |

Notable structural details: the write cursor `DAT_004e98a4` advances by the
first region length before the wrap test (`004d358a..004d359b`); on wrap the
cursor is reloaded from the second region pointer base; the circular reset
`DAT_004e98a4 = 0` fires when the cursor equals `DAT_004e4030`
(`004d35c8..004d35da`). Note `004d35a2` stores the advanced cursor into
`DAT_004e4030` on the wrap path - the "circular size" global doubles as the
wrap boundary and is consistent only because the buffer is exactly `0x8000`.

## 9. Comparison-harness requirements

1. Treat captured regions as one continuous PCM byte stream. Buffer/chunk
   boundaries are realtime artifacts and must not participate in equality.
2. Parse according to runtime globals, not hardcoded constants. For shipped
   oracle validation expect s16le stereo 22050 Hz.
3. Compare before applying the host/oracle OS-line digitized volume `G`.
   The captured bytes are before that OS mixer control. If the Rust mixer
   includes `G` in generated samples, either disable it for this comparison
   or compare in a separately documented domain.
4. Exclude MIDI/DirectMusic. The captured stream is the digitized software
   mixer only.
5. Establish oracle-vs-oracle comparison semantics before using this as a
   gate. Live repeated captures are continuity-valid but not absolute-byte
   deterministic: fill sizes, hit counts, and total bytes depend on realtime
   DirectSound positions and message/timer scheduling even when simulation
   input is deterministic. Use onset-aligned windows or metadata-driven
   alignment rather than weakening mixer correctness rules.
6. Record enough metadata to diagnose alignment: timer counter, write cursor,
   play position, fill length, and simulation/replay frame token.
7. Validate every capture run for stream continuity within the final audio
   stream generation: no missing accepted Unlock hit, no duplicated region,
   correct wrap ordering, and monotonic circular write cursor modulo
   `0x8000`. A write-cursor reset at `aud_init`/audio restart is generation
   boundary evidence, not a continuity violation.
