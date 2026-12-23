# .AI object behavior file format (decoded from CGOLD.PFF data)

Text format, `;` comments, sections delimited by `<` / `<<`. Objects in the
game are DATA-DRIVEN: each .AI file assembles 3DO parts + behavior routines
+ stats. The exe implements the named routines behind type-record function
pointers; `plyr` resolves to the player body at 004a7ec0, while other verbs
resolve to their own move/plot implementations. See
`docs/specs/ai-behavior-spec.md` for the binding-table evidence.

## Canonical record shape

The file is a line-oriented record. This schematic uses placeholders rather
than reproducing a shipped file:

```
>g                         # green-theater part list begins
<part-file>                # one model reference per line, with optional index comment
<                          # end of this theater's part list
>d                         # optional desert-theater part list
<
>s                         # optional snow/common part list
<<                         # end of all part lists
<plot-verb>,<part>,<cutoff>  # high/detail plot slot
<plot-verb>,<part>,<cutoff>  # medium plot slot
<plot-verb>,<part>           # low/far plot slot
<move-verb>
[<rate>]
[<control>]
[<frames>]
<                          # end of behavior binding
<0/1>                      # capability bits, in fixed order (3 lines)
<0/1>                      # team/target bits, in fixed order (4 lines)
<hit-points>
<object-class>
<display-name>
[<sound-number>]
[<sound-volume>]
[<sound-pitch>]
<                          # end of record
```

The exact bit order, parser rules, and shipped examples are specified in
`docs/specs/ai-behavior-spec.md`; this file is only the orientation summary.

## Vocabulary census (all 52 files)

### Plot routines (part animation/display logic)
| routine | used by | inferred meaning |
|---------|---------|------------------|
| 1prt | most static objects | display one part (params: part index, frame limit?) |
| face | explosions, smoke, fire, debris | billboard - always face camera |
| flr1 | hellfire, rocket, stinger | floor/altitude-related weapon logic |
| coma | PLAYER.AI | Comanche articulation (rotor, gun, gear - the big one) |
| 1pr2 | CHUNK (debris) | one part variant |
| 2psc | dead fuel tanks | two-part scale? |
| tre5/tre6/tr17 | oak/joshua/pine trees | tree rendering variants |
| glue | TRAIL | missile trail attachment |
| edit | STARTPOS | editor placeholder |
| ndot/fdot | TRACER | tracer dot rendering |

### Move routines (physics/behavior)
| routine | used by | inferred meaning |
|---------|---------|------------------|
| plyr | PLAYER | THE PLAYER FLIGHT MODEL |
| hell | HELLFIRE | hellfire missile ballistics (lock-on, lofting?) |
| stgr | STINGER | stinger missile |
| rock | ROCKET | unguided rocket ballistics |
| bull | TRACER | bullet/hitscan projectile |
| boom | all explosions | explosion lifecycle |
| coll | buildings/hangars/pads | static collidable structure |
| fuel | fuel/gas tanks, towers | flammable structure |
| tips | trees | tips over when hit |
| fall | dead aircraft | wreck falls from sky |
| bust | dead tower/tent | collapse |
| toss | CHUNK | debris ballistic toss |
| fire | FIRE | flame effect |
| towr | joshua tree | ? |
| edit | STARTPOS | editor-only |
| null | dead tanks | static |

### Object class enum (self-documented in file comment)
0=UNK 1=TaNK 2=AIR 3=COPter 4=GUN 5=MiSsiLe
- used by targeting, radar symbology, and behavior logic; not itself the
move-routine dispatch key.

### Theater-variant model system
>g/>d/>s swap part lists per theater (CMAH/CMBH/CMCH Comanche variants).
Some parts shared across theaters (rotor, interior, gun), body/gear/etc differ.
Player model has 24 parts (indices 0-23) incl. blur rotor states
(cmah_bl1/bl2 = rotor blur LODs!), articulated gun (ldr/ldl/ldk/ldj),
landing gear (lgr/lgl/lgk), wings (wpr/wpl), nose, fam(?), box.

## Significance for reimplementation
- Object behavior is doubly scripted: triggers (mission logic) + .AI move
  routines (physics/lifecycle). Both must be exact.
- The vocabulary is FINITE and enumerable - ~16 move routines implement the
  entire physics/behavior space of the game. plyr/hell/rock/stgr/bull are
  the flight-dynamics core; the rest are simple lifecycles.
- .AI files reference 3DO parts by name → the asset pipeline needs a 3DO
  loader; plot routines need the part-index mapping to be exact.
