# Ordnance visual effects oracle decode

Confidence: [BYTES] byte-verified, [DECOMP] decompile-visible, [INFER]
semantic inference, [OPEN] unresolved.

## Foundations

Type record = 0x42e204 + index*0x100 (256 bytes; older 64-byte readings are
Ghidra pointer-scaling artifacts). Fixed low slots: 1 Stinger, 2 land
explosion (`DIRTBOOM` or theater-variant `DUSTBOOM`), 3 water explosion
(`WETBOOM`), 4 smoke plume (`SMOKE`), 5 rocket, 6 Hellfire (also homing
variant), 7 cannon tracer, 8 bullet-impact effect (`DIRTHIT`), 9 large
explosion (`NUKEBOOM`), 0xb air explosion (`AIRBOOM`), 0xc debris (`CHUNK`),
0xd persistent fire (`FIRE`), 0xe deadcopt wreck, 0xf smoke-trail ribbon
(`TRAIL`), 0x10 deadefam/deadcoma aircraft wreck. Slot 0xa is `startpos`,
not an effect [EXTRACT].

### Plot LOD dispatch [DECOMP - resolved]

00450bf2 lines 17-31: scaled_depth = high32(DAT_0042988a * object_depth),
compared against template +0xc / +0x18 cutoffs selecting plot fnptrs at
+8/+0x14/+0x20; part-name table pointer template+0x30 + lod_base*4. Plot
line param 1 = base part index, param 2 = cutoff; third line has none.

## Render primitives

### FACE - cylindrical billboard [DECOMP]

Yaw = camera yaw DAT_0041be4c, pitch = 0, object roll preserved. Writes
object frame counter DAT_00492d80 low byte into flipbook register
template+0xae. Scale DAT_00447ae0[obj]. The `0xaaaa7` comparison is a
model-pointer validity check, NOT a range cutoff. Normal primitive for
explosions/fire/smoke/debris.

### GLUE - velocity-stretched trail segment [DECOMP]

Keyframe mechanism for the rocket smoke ribbon. Current position = head;
tail = head − stored velocity. Vertices whose original y low bit was set
(post-shift bit 0x80 after the loader's <<7) use the alternate translation;
ordinary vertices use current. Continuous ribbon primitive, NOT moving
particles.

### FLR1 - flare/motor-glow plot [DECOMP]

NOT "floor following" (corrects ai-format.md). Byte-decoded FLR1 renders the
selected polygon part with object pitch/roll/yaw and scale, then calls
004561a4 registering a screen-space flare: projects object position,
appends x/y/depth to flare arrays (cap 50). 004560b9 draws flare billboards
in the effects pass before sun flare. Flare scale ∝ 0x18000/(depth−10+0x30),
jittered by render RNG, drawn as FLARE.3DO rotated by camera roll. Flare
rendering is gated by DAT_004560ac - static byte evidence says it is set only
when the theater name begins GREN [BYTES, surprising: desert/snow may disable
missile flares; runtime confirmation requested]. The flare texture frame is
8 − 2×visible-corner-count through predicate 0045857b; exact per-pixel
details of that predicate remain open.

### Tracer dots NDOT/MDOT/FDOT [DECOMP]

Projection helper 00438264: projects position, depth key, z-test against
u16 depth buffer, returns framebuffer pointer if visible.
- NDOT: opaque center pixel tracer color + four orthogonal neighbors
  blended through 64K translucency table (blend_table + color*256 + old).
- MDOT: one opaque center pixel.
- FDOT: one blended center pixel.
Tracer color DAT_0045878c = nearest palette to byte triple (0xd8,0xc1,0x68)
warm yellow-white [channel order verify against 00417740].

## Weapon visuals

### Cannon tracer [BYTES+DECOMP]

TRACER.AI: bullet.3do; plot 1prt,0,4 / ndot,0,12 / fdot,0 - polygon model
near, NDOT cross mid, blended FDOT pixel far. The cutoff input is the
ordinary visibility-pass `forward_depth + object_radius` scaled by
DAT_0042988a; with BULL radius 0xaaaa8 and the normal cockpit scale 0x800
the centre-depth transitions are about 88 and 280 feet. Spawn: cadence
(tick & 7)==0, two
rounds of ammunition per one tracer object, template type 7, payload
hardcoded 3 overriding .AI, launcher velocity halved independently per axis
+ physical-forward impulse magnitude 0xd5552 (input as negative longitudinal
because positive longitudinal is aft), rotated through attitude, radius
0xaaaa8, scale 0x15555 [BYTES]. Projectile attitude is airframe pitch plus
the gun elevation servo and airframe yaw plus the gun azimuth servo; the
servos are not part of the cached mount position [BYTES]. BULL tick: ttl 300
even ages, gravity (global*3)>>3 = −582/tick, no drag, scan even ages,
terrain every tick; impact effect type 8 via 004a8693.

### Rocket [BYTES §9.5c + DECOMP]

Spawn 004a8df9: template type 5, launcher velocity unhalved, no impulse,
attitude inherited, sound hardcoded number 0x12 volume 4 pitch 0x10000.
Smoke puffs emitted every 4th tick ages 12–120 inclusive - burn-only, not
whole flight. Thrust is applied through age 120 inclusive; gravity starts at
age 240; cosmetic nose-drop starts only strictly after age 300; hard ttl is
strictly after age 900 [BYTES]. Collision scans are endpoint-only current-position
radius tests with no swept volume.

### Rocket smoke-trail chain - key mechanism [BYTES+DECOMP]

004a87d8 spawns trail object template 0x42f104 (type 0xf TRAIL):
position/orientation inherited, stored velocity = rocket velocity ×4 (`shl 2`
per axis), scale 0x15555, radius 0xffffc [BYTES]. TRAIL.AI: tra_h.3do;
glue,0,999999/glue,0,0/glue,0; move triple rate 4, animation register 3,
frames 8. Since BOOM does not integrate position, the velocity field is a
trail-vector encoding: tail reaches the rocket position ~4 ticks earlier =
previous puff head - adjacent segments join into a continuous ribbon. Do NOT
simulate moving smoke particles: emit stationary velocity-tagged ribbon
segments. The BOOM constructor starts frame/countdown at zero, so the first
tick immediately advances to frame 1; implement the recurrence rather than a
rounded `8×4` lifetime [BYTES].

### Stinger [BYTES+DECOMP]

Smoke puffs ages 12–720 inclusive on every fourth tick - sustained trail,
unlike rocket burn-only [BYTES]. Object impact: 5 debris, 1/32 velocity
transfer per axis, type-0xb AIRBOOM effect through 004a86dc; victim flags bit
0x10 set → the missile payload is changed to 0x1e before the effect spawn
[BYTES]. There is no explicit blast-pulse tick install on the AIRBOOM. Direct
victim damage still occurs because the impact exits through `004aa0fd`, which
kills the missile and subtracts missile payload from the victim once
[BYTES]. Terrain impact uses the land/water explosion helper.

### Hellfire / Sidewinder [BYTES+DECOMP]

HELLFIRE.AI: hell_h/hell_l.3do; flr1,0,3 / flr1,1,999999 / 1prt,1 - FLR1
registers engine flare/motor glow. hell tick 004a92eb contains NO call to
004a87d8 - no continuous smoke chain [BYTES]. Object and terrain impacts
spawn type-9 NUKEBOOM through 004a86dc and then explicitly overwrite the new
effect object's tick vector with blast-pulse tick 004acbce [BYTES]. Object
impact additionally spawns 5 debris and transfers 1/32 velocity per axis.
Generic missile spawn 004a846d: initial pitch offset +0x2d82d80 = exactly 4°
in oracle angular units, forward impulse −0x355, radius 0xffffc, target lock
inherited for guided. Sidewinder = Hellfire type 6 + tick override
004a96f5, same visuals and blast install.

## Effect lifecycles

### BOOM flipbook [BYTES]

BOOM decrements countdown `DAT_0049cd80`. When it reaches zero or below, the
countdown reloads from unsigned byte template+0xb0 (`rate`), the frame byte
`DAT_00492d80` increments, and the object deactivates when the incremented
frame reaches unsigned byte template+0xaf (`frames`). Construction zeroes both
frame and countdown, so the first tick immediately advances frame 0→1 and
reloads the countdown. Frame `n` first appears after `1+(n−1)×rate` object
ticks for n≥1; `rate×frames` is not the exact update-phase lifetime. BOOM
does not integrate position and does no damage.

The `.AI` move triple is `rate, animation-register, frames`; the middle value
is the model face-animation register, not a timing control. Extracted
values: AIRBOOM 5,1,19 hp 50; DIRTBOOM 4,2,23 hp 2; DUSTBOOM 4,1,30 hp 2;
WETBOOM 7,1,16 hp 1; NUKEBOOM 3,6,48 hp 3; DIRTHIT 5,1,7 hp 1; TRAIL 4,3,8
hp 1; SMOKE 5,7,32 hp 1; FIRE 4,1,4 hp 1 [EXTRACT].

### Blast-pulse tick 004acbce [BYTES]

004acbce is the same countdown/flipbook recurrence with an object scan and
damage call inserted on every countdown expiry. Because countdown starts at
zero, it scans once on the first tick. A scanned victim loses the effect
object's payload `DAT_0046cd80` on every pulse; the payload is not consumed.
The scan is endpoint/radius based and not swept.

HELL/Sidewinder impacts spawn type-9 NUKEBOOM and explicitly replace the new
effect object's tick vector with 004acbce. STGR and unguided rocket object
impacts spawn type-0xb AIRBOOM without that replacement; AIRBOOM is therefore
visual-only as an area effect. Direct-hit damage is separate: object impacts
exit through 004aa0fd, which kills the projectile and subtracts the
projectile's own payload from the victim once. `004aa0ba` is the kill-self-only
entry used for terrain impacts.

### Generic effect spawn 004a86dc [BYTES]

004a86dc is a template-indexed visual-effect constructor, not specifically a
wreck/fire spawner. Input EBX is the type index and EDI the source object.
It first invokes positional sound helper 0040db62 with packed `ax=0x0600`,
then claims a slot. The new object inherits only the source object's owner
link and x/z/y position. Roll is zeroed; scale is hardcoded 0x15555; tick,
type pointer, radius, and payload come from template +0x28/+0xa8/+0xa0;
frame and countdown are zeroed. It does not copy source pitch, yaw, velocity,
scale, sound-loop fields, or payload. It returns the new object index in ESI.
Consequently a blast object uses template hp as its pulse payload (NUKEBOOM 3
or AIRBOOM 50 if blast were installed), while direct-hit damage uses the
projectile's own payload.

### Wreck conversion and post-crash fire pairing [BYTES]

Aircraft wreck creation is mostly in-place retemplating, not a call to
004a86dc. In the player death path around 004aac80..004aadaf, the
`DAT_004a2d80[obj]==0` branch is an airborne crash countdown: at count 15 it
spawns 6 CHUNK debris and one type-0xb AIRBOOM. The nonzero branch spawns 12
CHUNK debris, calls 004a863a, and in campaign modes with `DAT_0040eb48 < 2`
copies tick/flags/hp/type pointer directly from type 0x10 into the same
aircraft object, converting it to deadefam/deadcoma wreck.

A representative ground-wreck destruction path at 0045b21a uses a different
pairing: `ebx=0xd; call 004a9cd0` creates persistent fire or a water burst,
then `call 004a88d2` creates the invisible smoke-plume emitter, and only then
retemplates the source object in place to type-0xe deadcopt wreck. Thus the
type-0xb generic effect constructor, wreck conversion, persistent flames, and
smoke plume are four separate mechanisms.

### Land/water explosion spawn 004a863a [BYTES]

Terrain material byte <0xf0 → type 2 land explosion with packed sound
`ax=0x0600`; byte >=0xf0 → type 3 water explosion with packed sound
`ax=0x0402`. Both branches jump into the common 004a86dc construction tail:
owner link and position copied; scale hardcoded 0x15555; tick/radius/hp from
template +0x28/+0xa8/+0xa0; frame/countdown zeroed.

### Explosion visual model [DECOMP]

AIRBOOM.3DO: 4 vertices, 2 triangles, 19 face records - consecutive faces
reference 3EX_0000..N textures as flipbook frames of one camera-facing
quad. Explosions are camera-facing textured flipbooks, not volumetric
particles.

### FIRE persistent object [BYTES]

004a9cd0 first tests terrain material: byte >= 0xf0 jumps to the land/water
explosion helper instead. On land it constructs a template type-0xd FIRE
object aligned to the terrain-cell height; scale is exactly 0x15555; life is
randomized `(rng & 0xff) + 0xf0` = 240–495. FIRE tick 004a9dfe advances only
when `(master_tick & 3)==0`: life −4 per such tick, frame increments and
wraps at template count - fire loops rather than playing once. It writes
DAT_00466d80 = 10 − min(life>>4, 6), a positional-audio loudness/range
parameter, not a visual LOD byte.

### Fire smoke emitter [BYTES]

004a88d2 constructs an invisible type-0 emitter at the source position. Its
tick 004a8937 acts when `(age & 0x1f)==0`: increment the child counter, emit
through 004a8993 while the counter is < 15, otherwise deactivate. Children
appear at ages 32 through 448 inclusive, exactly 14 children; the emitter
retires at age 480. Child template type 4: random roll, initial scale
constant 0x155550 exactly as stored (do not "correct"), custom tick 004a8a4f.
Child tick: scale +0xaaa/tick, rise +0x5555/tick, wind/thermal drift, frame
advance every 16 global ticks, retire at template frame count. This is the
persistent post-impact smoke plume.

### Residue lanes and visual role dispatch [BYTES]

The custom FIRE and smoke-child constructors are residue-honest: they write
their position, scale, frame/life control lanes, and selected attitude fields,
but leave the `00488d80` angular-spin lane and velocity lanes to the claimed
slot's previous occupant. Therefore `00488d80` is not an effect-role tag and
the exported velocity lanes are not flipbook-frame storage for these verbs.
Their identity is the constructor-installed tick vector, their visual frame is
`DAT_00492d80`, and their scale is `DAT_00447ae0`. A reimplementation that
redispatches rendering from spin/velocity residue misclassifies or freezes the
persistent fire/smoke plume even when the deterministic destruction lifecycle
terminates correctly.

### Debris [DECOMP]

FUN_004386d1 fixed template type 12, random tumble, fraction of parent
velocity, scale 0xaaaa8, hp 3. TOSS: gravity, collisions, age cap 600.
CHUNK plot verb per ai-format is 1pr2 - debris not necessarily
camera-facing [extract CHUNK.AI to confirm].

## Positional sound pairing [DECOMP]

FUN_0040db62 is a one-shot positional sound trigger, NOT sprite rendering:
camera-relative octagonal distance, attenuation radius from volume/range
byte in CL, bearing/pan vs camera yaw, pitch randomized (rng>>0x11)+0x10000.
.AI sound triple: sound number template+0xb1, volume +0xb2 (4=normal
5=softer), pitch +0xb4 (0x10000 normal). Persistent positional loops driven
by 004b2978 from DAT_00466580 (sound number), DAT_00466d80 (volume/range
class), DAT_00467580 (pitch). Sound-number-to-WAV table [OPEN].

## Corrections to older claims

- FUN_0040db62 is sound, not sprite rendering.
- FLR1 is flare/motor-glow, not floor following.
- DAT_00466d80 is positional-audio loudness/range, not visual LOD.
- FACE 0xaaaa7 comparison is a null-part validity check, not range cutoff.
- Missile initial attitude offset is exactly 4° (`0x02d82d80`), not 45° or
  16°.
- Emitter child count is exactly 14.

## Open byte-level work

Remaining ordnance-adjacent targets: 0045857b–004585d5 (flare rasterizer
pixel-predicate details) and runtime confirmation of the DAT_004560ac theater
flare gate. The effect spawn, blast pulse, scan variants, HELL/STGR impact,
smoke ribbon, persistent fire, and smoke emitter bodies are byte-decoded
above and in guided-weapons-spec.
