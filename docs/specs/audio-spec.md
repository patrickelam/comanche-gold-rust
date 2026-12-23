# Audio system specification

Oracle voice/mixer and trigger-audio semantics. Confidence: [DECOMP]
decompile-verified.

## Mixer voice pool [DECOMP]

- 16 software mixing voices (sound_play 00401642).
- Voice allocation scans slots 15 down to 0 and steals the voice with the
  numerically lowest volume/activity byte DAT_0040b76d[voice] - the
  quietest/inactive voice, NOT a semantic priority (fn-db "priority"
  wording is wrong).
- Ties prefer a voice already bound to the same sample pointer.
- Voice parameter packing: low byte = pan/control index, byte 1 = volume
  scalar; second argument playback rate, 0 defaults to 0x10000.
- Trigger voice parameter 0xc000 = control/pan byte 0x00, volume byte 0xc0.
- mixer_voice_patch 00401ded: bVar6 = param low byte (pan/control), bVar7 =
  param byte 1 (volume). intro_music_load confirms: CONCAT11(volume,
  0x40/0xc0) for left/right music pair.

## Trigger-audio channel [DECOMP]

- PLAY, PEND, and SQUA share ONE global sound allocation DAT_00460d40.
- Before any of them loads a replacement sample, the handler scans all 16
  mixer voices; if DAT_00460d40 is still active in any voice, the action
  returns without playing.
- At most one trigger-script sound can therefore be audible at once - this
  is the instructor/radio serialization mechanism.
- The previous allocation is freed only after the scan proves inactivity
  (trig_sound_submit 00463fb9).

## Retry/defer semantics [DECOMP]

- PLAY (00463e5c): busy scan BEFORE latching the rule edge state - a busy
  channel means the edge is not consumed; the rule retries on later
  evaluations while its condition remains true.
- PEND (00463ee4): busy scan before arming or firing; two-phase - first
  true edge arms a per-rule timer of operand × 30 ticks, a later evaluation
  after expiry plays. DAT_00460b20 is a global pending-audio timer
  serializing PEND arming - only one PEND can arm at a time; others retry.
- SQUA (00463db9): busy scan before rearming the cooldown - busy does not
  consume the firing.
- There is NO FIFO queue: waiting rules are retried in rule order under
  normal trigger semantics; if a condition goes false meanwhile the sound
  may never fire.

## Trigger cadence [DECOMP]

trigger_execute_tick 004a7df8: timers service per frame; the bytecode
interpreter runs only when (mission_tick & 0x1f) == 0 - every 32 ticks.
The older fn-db note implying per-frame interpretation is wrong.

## Interaction with non-trigger radio [DECOMP]

Several non-trigger radio/event voice paths also scan for active
DAT_00460d40 before playing indexed voice samples (0043a7c8:68-78,
004ac9f8:12-24, 004a7ec0:871-880) and use cooldown globals
DAT_004ac9f0/004ac9f4 - the trigger sample is treated as the
instructor/radio voice other voice events avoid interrupting. Reverse
exclusion is not symmetrical per current evidence.

## Reimplementation status

- cg-mission implements the shared logical trigger-audio allocation and
  defer-before-latch retry behavior for PLAY, PEND, and SQUA. There is no
  FIFO queue.
- The host uses one persistent rodio sink for trigger sounds and mirrors its
  queue-completion state into the runtime before trigger evaluation, the host
  analogue of the oracle's active-mixer-voice scan. When a sound starts the
  host also decodes the WAV duration, converts seconds to fixed 60 Hz sim
  ticks, and feeds that endpoint back as the provisional/fallback ownership
  interval; missing or undecodable playback clears the allocation.
- Weapon and explosion samples use independent non-trigger voices.
- Remaining exactness gaps: non-trigger radio/event voice paths scanning
  the same allocation, exact mixer volume/pan/control packing and stealing,
  positional audio, and KDA sample playback.
- Waypoint capture can advance multiple waypoints per tick and the 200 ft
  radius is prototype - a possible secondary timing contributor, but not
  an override of trigger-audio serialization: the oracle serializes trigger
  audio even when edges coincide.
