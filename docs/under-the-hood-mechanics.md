# Comanche Gold mechanics

This is a player-facing guide to the retail game's mechanics. Mission scripts, custom missions, and the modern project's tuning options can change some of this behavior.

The simulation advances 60 times per second. AI decisions, weapon validation, trigger checks, and damage all happen on that fixed cadence.

## Detection and targeting

Computer-controlled units use the same basic targeting rules on both sides. A target normally must be:

1. inside its own detection radius;
2. inside the scanning unit's scan direction;
3. visible over the terrain heightfield.

Only terrain blocks this targeting line. Buildings, trees, smoke, and other objects do not.

### Scan direction

The normal threat scan covers the front half of the scanning unit. A placement can instead be marked omnidirectional, which lets it scan in every horizontal direction. There is no separate vertical scan cone. Altitude matters because it changes terrain line of sight and, for the player helicopter, detection radius.

Scan direction is part of the mission placement, not a permanent vehicle trait. The same vehicle type can scan front-only in one mission and omnidirectionally in another. Griffin 2-7 follows the same rule. Mission scripting can change the setting while the mission runs. In the web mission editor it is exposed as the raw numeric placement `control` field rather than a labelled checkbox.

Passive or hold-fire units can still update mission-script awareness memory. That memory can tell triggers that something was seen, but it is not shared team spotting. Each shooter still needs its own valid fire-control target.

Omnidirectional scanning lets a unit notice targets behind it. It does not let it shoot immediately. Helicopters still turn, tank turrets still traverse, fixed-wing aircraft still line up, and turreted vehicles scan relative to the hull rather than the current turret angle.

### Detection range

Detection is deterministic. There is no spotting percentage or random roll.

The detection radius belongs to the target: it describes how visible the target is. If the observer is inside that radius, the scan direction and terrain checks pass, detection can occur. Horizontal distance is used.

Most non-player objects derive their radius from object size, clamped roughly between 1,075 and 3,525 feet. Important targets gain about 325 feet.

The player helicopter is different. Its radius changes continuously with height and configuration. With gear up, bay closed, no EFAMS, and no cannon fire:

| Height above terrain | Approximate detection radius |
|---:|---:|
| 25 ft or lower | 177 ft |
| 125 ft | 977 ft |
| 225 ft or higher | 1,777 ft |

Between 25 and 225 feet, each extra foot of height adds about 8 feet of radius.

Additional exposure:

| Exposure | Radius increase |
|---|---:|
| Landing gear fully down | +240 ft |
| Internal weapon bay fully open, without EFAMS | +384 ft |
| Cannon firing noise | +300 ft while active |
| EFAMS installed | +480 ft |

Gear and bay penalties scale with mechanism position. Cannon noise lasts about an eighth of a second after an accepted shot. With EFAMS, the gear and bay increments are much smaller because the constant +480-foot penalty already represents the exposed stores.

### Target priority

The scanner ranks targets by distance with large priority penalties:

- unimportant targets are penalized by about 5,000 feet of equivalent distance;
- Griffin 2-7's air-only or ground-only orders penalize important targets of the wrong class by about 4,000 feet.

“Important” is object data, not a judgment made by the AI. Because the penalties are large, important targets usually beat unimportant ones. Within the same priority class, closer usually wins.

Units periodically reconsider targets. Aircraft threat scans run at roughly 4.3-second quanta. Griffin 2-7 and many ground weapons reconsider a healthy target at roughly 8.5-second quanta. A targetless or invalidated unit can scan at its next 16-tick decision pass.

### Breaking a lock

Fire-control validation repeats about four times per second and includes terrain line of sight. Putting a ridge between yourself and the shooter normally breaks the target at the next validation.

After a target has been accepted, ordinary validation does not repeat the original radius or scan-direction test. Flying farther away or getting behind the shooter usually does not break the lock. Breaking terrain line of sight, destroying either object, or a later priority rescan can.

Three related systems have different rules:

1. Mission awareness is sticky trigger memory. It can remain after a firing lock is gone.
2. Player target memory can retain up to six targets. If terrain blocks one, the memory keeps its last known position indefinitely; it does not track movement while hidden.
3. Missiles in flight use their own guidance rules.

Missile behavior:

- A normal Hellfire follows the launcher's current lock. If the lock is lost, guidance stops but the missile keeps flying. Locking a target again, even a different one, can resume guidance toward that target.
- A Stinger is fire-and-forget. It keeps its own target copy and does not perform a terrain line-of-sight test in flight. Terrain can still physically stop it. Its lock is permanently lost if the target becomes invalid or the steering error exceeds roughly 150 degrees.
- Griffin 2-7's Hellfire-type missiles are fire-and-forget.

## Griffin 2-7

Griffin 2-7 has 40 hit points. Normal single-player initialization gives him:

- 23 rockets;
- 6 Stinger-type missiles;
- 8 Hellfire-type missiles.

The placement's finite-ammunition setting decides whether those counts are enforced, so he can appear to have unlimited ordnance in some missions.

He normally starts his rotor when the player first raises collective, when given a target, or after about 20 seconds. His obstacle avoidance is basic: he mostly climbs over obstructions. Near hold or formation points he receives small randomized control inputs, so he drifts or orbits instead of holding a perfect hover.

### Target handoff

Select the wingman/team weapon with **N**, then fire while a target is locked. No ammunition is used.

This assigns a target; it does not order an immediate missile launch. On Griffin's next decision pass, he copies a valid handoff directly into his target lane even if he has not scanned the target himself. He then turns or moves toward it and uses his normal weapon-selection rules.

A handoff bypasses normal target validation, so terrain does not break the lock. Griffin's fire is suppressed while terrain blocks his line of sight, but the target remains assigned. The handoff clears when the target stops being a valid target object. It takes precedence over his standing order, including Follow and Evade.

Firing with no target, or with the same target as the previous handoff, does nothing. Targeting Griffin or firing while Griffin is dead writes the handoff slot before the attempt is rejected. The roughly two-second radio cooldown and busy radio voice suppress only the acknowledgement; they do not prevent the handoff itself.

That write-before-rejection order creates a retail quirk: a rejected target can still become the recorded “previous” handoff. If a valid handoff appears impossible, lock a different target and try once, then lock the desired target and try again. Even a rejected intermediate attempt replaces the stale record.

### Weapon choice

Griffin 2-7's cannon is his common default, especially against ordinary targets. Every few seconds he can receive a missile opportunity against an important target:

- important air-flagged targets favor Stinger-type missiles;
- important targets without the air flag favor Hellfire-type missiles;
- the alternate-weapon placement setting substitutes rockets for the missile he would otherwise use;
- he must point within roughly 17 degrees before firing.

The rocket setting is not a range or soft-target rule. Stock placements rarely enable it. “Air” is an object-data flag, not a visual judgment, and that bit is sometimes reused as a goal marker.

His Hellfire-type missile uses the normal model and 100 damage, but becomes fire-and-forget after launch. He does not need to keep guiding it.

Within roughly 40 horizontal feet of the player, friendly-fire safing can suppress his fire.

### Orders

Press **M**, then a digit:

| Order | Name | Behavior |
|---:|---|---|
| 1 | Follow and Engage | stay near the player and attack suitable threats |
| 2 | Engage Air | prefer and retain aircraft targets |
| 3 | Engage Ground | prefer and retain ground targets |
| 4 | Follow and Evade | weapons hold; movement logic can still approach threats |
| 5 | Scout Ahead | move to a point ahead of the player's position when ordered |
| 6 | Cover Me | attack an important enemy that is attacking the player |
| 7 | Stay Here | hold the current position while still scanning and fighting |
| 8 | Patrol Base | return toward the stored home point; not a careful patrol circuit |

Order 9 is an internal test/debug kill command, not a normal player order.

Follow and Evade is not stealth mode. It does not reduce Griffin's detection radius or prevent enemies from attacking him. It is primarily weapons-hold behavior.

## Vehicle weapons

Appearance does not always indicate behavior. Different models can share the same weapon logic. Team membership chooses whom they attack; it does not give friendly and enemy copies different weapons.

### Helicopters

Enemy helicopters normally use cannon, rockets, and Stinger-type missiles:

- cannon is the normal weapon and fires in bursts;
- every few seconds they can receive a missile shot;
- the alternate-weapon placement setting substitutes a rocket for that missile;
- target type and importance do not change the weapon selection.

They generally must point within about 21 degrees of the target before direct fire. Turning, validation, and firing opportunities make their fire pulsed rather than continuous.

The CH-53 uses the same weapon brain, though most stock placements are passive. The Chinook constantly re-enables passive/hold-fire, so treat it as an unarmed transport.

Stock enemy helicopters do not normally fire Hellfire-type missiles. The shared dispatcher contains that branch, but normal helicopter fire control does not select it. Griffin 2-7 is the exception because wingman logic can select it against important non-air targets.

### A-10, Su-25, and AC130

These aircraft share fixed-wing attack logic and fire a 51-damage straight-flying shell. Their firing cone is narrow, roughly ±8 degrees from the nose. They continue steering toward targets out to roughly ±22 degrees and make wider turns beyond that.

The AC130 fires forward in game mechanics. It is not modeled as a side-firing gunship.

### Ground vehicles

| Type | Examples | Behavior |
|---|---|---|
| Heavy cannon vehicles | T80, T90, M1A2, M109, Zhukov | fire a 51-damage shell |
| Missile vehicles | BMP-2, M3, SA-8, SA-9, SA-13, WZ504, 2S6M | fire Stinger-family missiles, or rockets with the alternate branch |
| Light gun vehicles | BRDM, WZ551, ZSU-23 | fire 3-damage tracer rounds |
| Gun emplacements | ARROW, Vulcan | stationary direct-fire guns |
| Unarmed vehicles | MLRS, SPLAV, HMMWV, trucks | move but do not fight |

Ground turrets must traverse. They fire only within about 4 degrees of the desired bearing, so fast crossing movement can keep them tracking without firing.

### Ships

Nanuchka and Neustrashimy use light turret guns. Within roughly 40 degrees of the bow they can launch Stinger-family missiles. Shaldag uses light direct-fire guns only. LCAC hovercraft are transports.

### Approximate fire rates

These are upper-end rates while aimed with a visible target. Real combat is slower when the shooter is turning, blocked, or waiting for its next opportunity.

| Shooter or weapon family | Rough rate while aimed |
|---|---|
| Player cannon, healthy | about 7.5 tracers/sec (15 rounds/sec) |
| Player cannon, heavily damaged | about 2 tracers/sec (4 rounds/sec) |
| AI helicopter cannon, normal placement | up to about 4 shots/sec in bursts |
| AI helicopter cannon, slow placement | about 1 shot every 4 sec |
| AI helicopter rocket or missile | about 1 every 4 sec, or 1 every 8.5 sec for slow placements |
| Fixed-wing heavy shell, normal placement | up to about 3.75 shells/sec |
| Fixed-wing heavy shell, slow placement | about 1 shell/sec |
| Direct-fire ground gun, normal placement | up to about 3.75 shots/sec |
| Direct-fire ground gun, slow placement | up to about 2 shots/sec |
| Ground missile vehicle, normal placement | up to about 1 missile/sec |
| Ground missile vehicle, slow placement | about 1 missile every 4 sec |
| Nanuchka/Neustrashimy bow missile, normal placement | up to about 2 missiles/sec |
| Nanuchka/Neustrashimy bow missile, slow placement | about 1 missile/sec |

Many stock tanks and mobile SAMs use the slow placement setting, so their observed rate is much lower than the mechanical maximum.

## Damage, guidance, and explosions

Damage subtracts hit points. Damage equal to or greater than the remaining hit points destroys the object.

| Weapon | Direct-hit damage | Notes |
|---|---:|---|
| Player cannon | 3 per tracer | one tracer represents two rounds |
| AI cannon/tracer guns | 3 | light vehicles, ships, and helicopter cannons |
| Heavy shell | 51 | tanks and fixed-wing attackers |
| Rocket | 15 | unguided; impact also pushes the victim slightly |
| Stinger | 15, or 30 against aircraft | fire-and-forget anti-air missile |
| Hellfire | 100 | normally follows the launcher's current lock |

Rocket damage is direct-hit damage, not a separate damaging explosion pulse. Stinger direct hits also do not create the large repeated blast. Hellfire impacts do create a large pulsing explosion in addition to direct-hit damage.

Some explosion objects pulse repeatedly. Each pulse damages at most one object: the first victim found by the collision scan. A victim that stays in the collision area can be hit repeatedly. Some visible explosions are visual-only.

There is no edge-of-blast reduction and no friendly-fire protection.

| Explosion | Damage per pulse | Pulses | Worst-case total |
|---|---:|---:|---:|
| Large missile explosion | 3 | 48 | 144 |
| Shorter land explosion | 2 | 23 | 46 |
| Longer land explosion | 2 | 30 | 60 |
| Water explosion | 1 | 16 | 16 |

The worst case assumes the same victim remains inside and is selected by every pulse.

### Artillery

Artillery is off-map fire support, not a weapon fired from the helicopter. It requires a target lock. Firing snapshots the designated position, then 49 shells land around that area over time. Each shell creates a land or water pulsing explosion. It is an area weapon best used against groups, buildings, and targets that cannot move away.

## Hit direction

Hit direction does not change hull hit-point loss. A 15-damage rocket removes 15 hit points regardless of where it hits.

Direction does affect aircraft system damage after a survivable hit:

- front-sector hits damage the nose/avionics system;
- side-sector hits damage the main rotor;
- rear-sector hits damage the engine/rear-aircraft system.

Directional system damage is half the incoming weapon damage, rounded up, plus one. A 15-damage rocket causes 9 system damage; a 100-damage Hellfire causes 51.

About one hit in eight instead damages the stability/flight-control system for one quarter of the incoming damage plus one, after discarding fractions.

System health starts at 10. Lower values degrade the aircraft; zero or below means failure.

## Hit-point reference

<details>
<summary>Expand hit-point tables</summary>

### Player and wingman

`PLAYER`, `PLAYBUFF`, and `PLAYXTRM` are stock player types selected by the mission author. Starting hull health therefore differs between stock missions. This is original mission data, not a modern difficulty system.

| Aircraft | Hit points |
|---|---:|
| Normal player helicopter (`PLAYER`) | 20 |
| Tougher player version (`PLAYBUFF`) | 30 |
| Toughest player version (`PLAYXTRM`) | 40 |
| Griffin 2-7 | 40 |

### Helicopters

| Helicopter | Hit points |
|---|---:|
| Apache | 25 |
| Hind | 25 |
| Hokum/Werewolf | 25 |
| Havoc | 20 |
| Super Cobra | 20 |
| Gazelle | 20 |
| Rooivalk | 20 |
| Tiger | 20 |
| Mi-8 Hip | 20 |
| MH-60 | 20 |
| CH-53 | 20 |
| Chinook | 50 |

### Fixed-wing aircraft

| Aircraft | Hit points |
|---|---:|
| A-10 Warthog | 90 |
| Su-25 Frogfoot | 90 |
| AC130 | 90 |

A Frogfoot has 90 hit points. Three 30-damage anti-air Stinger hits exactly destroy one.

### Tanks and gun vehicles

| Vehicle | Hit points |
|---|---:|
| M1A2 | 90 |
| T90 | 90 |
| T80 | 80 |
| M109 | 50 |
| Zhukov | 150 |
| BRDM | 50 |
| WZ551 | 50 |
| ZSU-23 | 50 |
| Vulcan gun | 10 |
| ARROW anti-aircraft gun | 10 |

### Missile and radar vehicles

| Vehicle or object | Hit points |
|---|---:|
| BMP-2 | 50 |
| M3 | 50 |
| SA-13 | 50 |
| SA-8 | 50 |
| SA-9 | 50 |
| WZ504 | 50 |
| 2S6M | 50 |
| SA-6 | 50 |
| SA-2 | 15 |
| Silkworm | 15 |
| Flatface radar | 20 |

### Artillery, transport, and support vehicles

| Vehicle | Hit points |
|---|---:|
| MLRS | 30 |
| SPLAV | 30 |
| SCUD | 25 |
| M977 truck | 20 |
| HMMWV | 15 |
| M35 trucks | 15 |
| M978 fuel/support truck | 1 |
| Fuel trucks | 1 |
| Locomotive | 35, or 90 for the US variant |
| Boxcar or flatcar | 30 |
| HMMWV-carrying flatcar | 50 |

### Ships

| Ship | Hit points |
|---|---:|
| Neustrashimy | 250 |
| Nanuchka | 250 |
| Shaldag | 80 |
| LCAC hovercraft | 50 |
| Cargo ship | 375 |
| Odessa/Yankee mission ships | 250 |

A Hellfire does 100 direct damage. Its large explosion can add up to 144 blast damage if every pulse selects the same large hull. Against a 250-hit-point Nanuchka or Neustrashimy, that can leave 6 hit points, or exactly two player-cannon tracer hits.

### Military structures and equipment

| Object | Hit points |
|---|---:|
| Large satellite array/dish | 150 |
| Small uplink dish | 10 |
| Mine structure | 100 |
| Radar/antenna tower | 15 |
| Guard tower | 15 |
| Nuclear storage tanks | 10 |

Small houses, trees, animals, debris, and decorative civilian props are omitted.

</details>
