# Aircraft dossiers — real-world data and flight-profile rationale

Research notes and the rationale behind the baked roster values. The
implemented values live in the per-aircraft modules of
`engine/crates/cg-aircraft/src/` — one Rust file per helicopter carrying
its sim profile as a typed deviation literal over the Comanche baseline.
This document records the real-world statistics they were derived from
and the design decisions behind them. Every value is tuned against the stock
Comanche profile, which is the oracle's own tuning rather than the real
RAH-66's published performance. Where the real aircraft and the game
calibration disagree, gameplay continuity with the oracle wins ties.

## Calibration framework

### The baseline: stock Comanche (oracle tuning)

| | |
|---|---|
| MTOW | 7,896 kg (mission weight ~5,600 kg) |
| Power | 2 × T800, 1,200–1,440 shp each (~360 shp/t at MTOW) |
| Dash speed | 330 km/h |
| Service ceiling | 4,566 m |
| Gun | XM301 20 mm 3-barrel chin turret, 500 rds |
| Oracle game traverse | ±60° azimuth, −50°/+22° elevation |
| Stores | 6 internal + 8 EFAMS = 14 Hellfires, 56 rockets |

The oracle stock profile constants these values scale against:

```
gravity_bias = -1552        lift_scale = 1.0         cyclic_gain = 98304
attitude_spring_rate = 5    pedal_gain = 3584        flapback_onset = 218584
flapback_strong_onset = 235776  wind_scale = 1.0     turbulence_scale = 1.0
detection_scale = 1.0       sensor_range_scale = 1.0 ceiling_altitude = 98566144 (94<<20)
hull = 20                   cannon_payload = 3       cannon_rof_scale = 1.0
cannon_rounds_per_shot = 2  cap_cannon = 500         cap_rockets = 56
cap_hellfires = 14          cap_stingers = 6
```

### How real statistics map to knobs

- **gravity_bias** — the integrator's weight/heft knob. Scaled by MTOW
  ratio vs the Comanche, compressed toward the middle so nothing feels
  broken.
- **lift_scale** — engine power. Scaled by power-to-weight ratio (shp per
  tonne at MTOW) vs the Comanche's ~360 shp/t.
- **flapback_onset / strong_onset** — top-speed knobs. Scaled by real max
  level speed ratio vs the Comanche's 330 km/h dash.
- **cyclic_gain / pedal_gain** — agility in raw oracle units. Subjective;
  anchored on rotor configuration, disc loading, and reputation.
- **attitude_spring_rate** — stability. Heavier platforms are more stable.
  Coarse integer scale: stock 5, light/agile 4, heavy 6–7.
- **wind_scale / turbulence_scale** — susceptibility. Heavy aircraft
  weather-vane less.
- **ceiling_altitude** — scaled by real service-ceiling ratio.
- **detection_scale** — the RAH-66 is the stealth benchmark (RCS smaller
  than a Hellfire missile); everything else is easier to spot. Scaled by
  size and signature treatment.
- **sensor_range_scale** — anchored on sensor fit (Longbow FCR best-in-class).
- **Angles** — the profile literals author decimal degrees through the
  `deg` conversion helper. Azimuth is relative
  to the nose; negative is RIGHT of boresight in oracle units, positive
  left. The azimuth window is asymmetric-capable and the fire-control
  solution windows it in center/half-width form so the peg edge is
  continuous across the anti-meridian.
- **cannon_payload** — stock 3 ≈ 20 mm class. 30 mm ≈ 4–5, 12.7 mm ≈ 1–2,
  minigun rifle-caliber ≈ 1.

## AH-64D Apache Longbow

| | |
|---|---|
| MTOW | 10,105 kg |
| Power | 2 × T700-GE-701C, 1,900 shp each (~376 shp/t) |
| Max speed | 293–309 km/h |
| Service ceiling | 6,400 m |
| Gun | M230E1 30 mm chain gun, ±86° az, +11°/−60° el, 625 rpm, 1,200 rds |
| Hardpoints | 4 pylons (2 per stub wing), articulate +4°/−15° |
| Typical load | 16 Hellfires, 76 Hydra rockets |

The heavy western benchmark. Slower than the Comanche but a much heavier
punch; the M230's ±86° traverse and deep −60° depression are its
signature. Power-to-weight nearly identical to the Comanche — heavy but
not underpowered. Chain-gun rate of fire is deliberately pulled back.

## Mi-28N Havoc

| | |
|---|---|
| MTOW | 11,700 kg |
| Power | 2 × TV3-117VMA, 2,194 shp each (~375 shp/t) |
| Max speed | 324 km/h |
| Service ceiling | 5,700 m |
| Gun | 2A42 30 mm chin turret, ±110° az, +13°/−40° el, selectable 200–800 rpm, only 250 rds |
| Hardpoints | 4 pylons |
| Typical load | 16 Ataka ATGMs + 40 S-8 rockets (or 10 S-13) |

The Russian Apache analog: same weight class, same power loading, similar
speed. Widest gun traverse of the roster (±110°) but carries only 250
rounds — a fifth of the Apache's supply. Heavily armored.

## Mi-24 Hind

| | |
|---|---|
| MTOW | 12,000 kg |
| Power | 2 × TV3-117, 2,200 shp each (~367 shp/t) |
| Max speed | 335 km/h — fastest of the roster; wings provide up to ¼ of lift at speed |
| Service ceiling | 4,500 m |
| Gun (Mi-24P) | fixed twin GSh-30K 30 mm on the right fuselage side, 750 rds |
| Gun (Mi-24D/V) | chin-turret Yak-B 12.7 mm 4-barrel, 1,470 rds |
| Hardpoints | 4 pylons + 2 wingtip rails (6 stations) |
| Typical load | rocket pods + 4–8 ATGMs; up to 128 S-5 rockets |

The flying tank: armored against 12.7 mm fire, big and fast but ungainly.
The game model carries paired right-side heavy cannon one above the other,
in the Mi-24P's flavor rather than the D/V chin turret. The lower gun is
the fire-control master, trainable only a little in azimuth (−15°/+10°)
but generously in elevation (−50°/+20°); the upper gun copies that solution
and impacts high only through its physical muzzle offset. The barrels
alternate rather than fire in unison, each spending from the shared pool,
and hit at full 30 mm payload. The 128-rocket cap is the historical Soviet
volume fit, embraced deliberately; ATGMs cap at 8.

## EC-665 Tiger

| | |
|---|---|
| MTOW | 6,600 kg |
| Power | 2 × MTR390, 1,464 shp each (~444 shp/t) |
| Max speed | 315 km/h |
| Service ceiling | 4,000 m — lowest of the western attack types |
| Gun | 30M781 30 mm chin turret, ±90° az, +28°/−25° el, 750 rpm, 450 rds |
| Hardpoints | 4 stations |
| Typical load | 8 HOT/PARS-3 ATGMs + 4 Mistral AAMs, or 44 rockets |

The modern lightweight: best power-to-weight ratio after the Cobra,
composite airframe, genuinely agile. Low service ceiling is its one weak
stat, and it carries fewer heavy stores than the Apache/Havoc class —
twelve hardpoint slots rather than sixteen.

## Denel Rooivalk

| | |
|---|---|
| MTOW | 8,750 kg (typical mission 7,500 kg) |
| Power | 2 × Makila 1K2, 1,900 shp each (~434 shp/t at MTOW, ~507 at mission weight) |
| Max speed | 309 km/h |
| Service ceiling | 6,100 m — best hover-out-of-ground-effect of the class |
| Gun | F2/GA-1 20 mm chin turret, 600–750 rpm, 700 rds |
| Hardpoints | 3 per stub wing (inner 670 kg, outer 285 kg, wingtip 260 kg) |
| Typical load | 8–16 Mokopa ATGMs, 38 or 76 FFAR rockets, Mistral wingtip AAMs |

Designed around agility and hot-and-high performance; its hover ceiling
exceeds every other aircraft here. Power-rich at typical mission weight.
Turret traverse limits are estimated — published sources do not give them.

## AH-1W Super Cobra

| | |
|---|---|
| MTOW | 6,690 kg |
| Power | 2 × T700-GE-401, 1,680 shp each (~502 shp/t — the power monster) |
| Max speed | 352 km/h — fastest western type here |
| Service ceiling | 3,720 m — lowest of the roster |
| Gun | M197 20 mm 3-barrel Gatling, ±110° az, +21°/−50° el, 750 rpm, 750 rds |
| Hardpoints | 4 stations |
| Typical load | 8 TOW or 8 Hellfires + 2 Sidewinders, Hydra/Zuni rockets |

Two-blade rotor, narrow fuselage, huge power margins: the classic pilot's
gunship. Snap-quick responses and the highest top speed, but altitude
performance is poor and the airframe is thin — survivability is speed.

## Ka-50 Werewolf

| | |
|---|---|
| MTOW | 10,800 kg |
| Power | 2 × TV3-117VMA, 2,200 shp each (~407 shp/t) |
| Max speed | 340–350 km/h |
| Service ceiling | 5,500 m |
| Gun | 2A42 30 mm semi-rigid right-side mount: az −2.5°/+9°, el +3.5°/−37°, 460 rds |
| Hardpoints | 4 pylons (+2 wingtip rails), tilt 10° downward |
| Typical load | 12 Vikhr ATGMs + S-8 rocket pods |

Coaxial rotors: no tail rotor power loss, unlimited turn rate, controlled
sideways/rearward flight past 100 km/h — uniquely agile for its size, and
the profile's pedal gain reflects it. The real cannon traverse is
asymmetric (−2.5°/+9° azimuth), unrepresentable in the schema's window;
the implemented ±5° symmetric window with the documented +3.5°/−37°
elevation is the gameplay concession — nearly fixed in azimuth but with
real vertical reach. The mined body attachment places the muzzle
off-center right exactly like the real mount.

## SA-342 Gazelle

| | |
|---|---|
| MTOW | 2,000 kg — less than a quarter of the Comanche's weight class |
| Power | 1 × Astazou XIV, 590 shp (~295 shp/t) |
| Max speed | 265–310 km/h |
| Service ceiling | 5,000 m |
| Gun | M621 20 mm fixed forward on the right side, 300/740 rpm selectable |
| Hardpoints | 1 rack per fuselage side |
| Typical load | 4–6 HOT ATGMs, or 2× Mistral + cannon, or light rocket pods |

The light scout/anti-tank mosquito. Tiny, nimble, fragile; single engine.
Not a gunship — its niche is being hard to see and hard to hit. The creative
fit mirrors the mined +232k right-fuselage M621 position with a left
wing-root gun. Each cannon solves its own parallax and training limits on
the locked target, the HUD carries both reticles, and the pair alternates
fire from the shared belt. A mount that cannot train far enough still fires
from its pegged limit.

## MH-60L Black Hawk — the door gunner

| | |
|---|---|
| MTOW | 7,700 kg base; ~10,000 kg in DAP gunship trim |
| Power | 2 × T700-GE-701C, 1,940 shp each |
| Max speed | 296 km/h |
| Service ceiling | ~5,700 m |
| Gun | no internal gun — the profile fits an M134-class door minigun |
| Hardpoints | ESSS stub wings, 2 pylons per side (4 total) |
| Typical DAP load | 16 Hellfires, Hydra pods, chain gun, Stingers |

The creative fit: instead of the DAP's forward-firing pylon cannon, the
Blackhawk flies as a door-gunner platform. Miniguns train from both doors
in mirrored non-overlapping windows — −130°/−20° right and +20°/+130°
left — so the pilot must fly tangentially to the target, sideways-on,
exactly like working a door gun. Only the gun nearest the locked target's
side is eligible to fire; the shared belt therefore keeps the original
single-gun consumption rate. The mined body attachment already sits at the
off-center-right door position, mirrored for the left mount.

The minigun mechanics: rate of fire scaled 4× over the stock cannon
cadence (~30 rounds/sec), one round accounted per tracer instead of the
stock two, damage a single point per hit, and a deep 3,000-round belt.
Volume of fire is the weapon; individual rounds are rifle-caliber
irrelevant against armor.

## Mi-8MT / Mi-17 Hip

| | |
|---|---|
| MTOW | 13,000 kg — the heaviest of the roster |
| Power | 2 × TV3-117MT, 1,950 shp each (~300 shp/t) |
| Max speed | 250 km/h — the slowest |
| Service ceiling | 5,000 m |
| Gun | nose/pintle machine gun, fixed forward |
| Hardpoints | 6 pylons (3 per side) |
| Typical load | 6× UB-32 pods (192 S-5 rockets), gun pods, bombs |

The rocket truck. Slowest and heaviest of the roster, underpowered at
gross weight, but the volume fit is unmatched — the 192-rocket cap is
the historical six-pod loadout, embraced deliberately. The real Hip's
anti-tank weapon was the AT-3 Sagger, manually steered by joystick all
the way in — nothing like fire-and-forget. That lineage maps onto the
beam-riding ATGM behavior: the missile class is available up to a
sixteen-round fit, while the default remains the rocket-pod
loadout that defines the airframe.

## Comanche variants (buff / xtrm)

Pure stock copies with hull pinned: buff 30 hp, xtrm 40 hp per the .AI
authored hit points. No deviation from the oracle airframe otherwise.

## Cross-roster summary

| Aircraft | feel | speed | ceiling | gun | stores | hull |
|---|---|---|---|---|---|---|
| Comanche | balanced baseline | 1.00 | 1.00 | ±60°, payload 3 | 14+56+6 | 20 |
| Apache | heavy puncher | 0.91 | 1.40 | ±86°, payload 5, slow ROF | 16+76 | 25 |
| Havoc | heavy, widest traverse | 0.98 | 1.25 | ±110°, only 250 rds | 16+80 | 25 |
| Hind | fast armored truck | 1.02 | 0.99 | paired alternating 30mm, payload 10 | 8+128 | 30 |
| Tiger | light modern | 0.95 | 0.88 | ±90°, payload 4 | 8+44 | 18 |
| Rooivalk | power-rich hot-and-high | 0.94 | 1.34 | 20mm, 700 rds | 16+76 | 20 |
| Scobra | power monster, low ceiling | 1.07 | 0.81 | ±110°, 20mm | 8+76 | 15 |
| Werewolf | coaxial agility | 1.05 | 1.20 | ±5°/−37°, payload 5 | 16+80 | 25 |
| Gazelle | light nimble mosquito | 0.88 | 1.10 | twin independently trained 20mm | 4+24 | 12 |
| Blackhawk | door gunner | 0.90 | 1.15 | side-selected ±20/±130° door guns, payload 1 | 16+76 | 20 |
| Mi-8 | slow heavy rocket truck | 0.76 | 1.10 | fixed MG | 16+192 | 20 |

## Known soft spots

1. **Hind/Rooivalk turret traverse limits** are estimated — published
   sources do not give exact degrees for either.
2. **Detection scale** is scaled by physical size/signature; what the
   sim's detection model actually keys on is worth confirming before
   leaning further into stealth differences.
3. **Outer pylon positions** on every quad-pylon airframe are synthesized
   at 1.6× the mined inner lateral span — no measured data exists yet.
4. **Werewolf elevation asymmetry** (+3.5°/−37°) is represented exactly,
   but the azimuth is the symmetric ±5° concession rather than the real
   −2.5°/+9°.
