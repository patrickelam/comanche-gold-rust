# Mission manifest

Mission stems are case-insensitive at the engine boundary. Retail single-player missions live in `RESOURCE.PFF`; shared terrain, object, audio, and menu assets may come from `CGOLD.PFF`. The engine mounts both archives automatically when either one is supplied.

Run a mission directly from `engine/`:

```sh
cargo run -p comanche -- mission C1M1
```

Useful shortcuts:

```sh
cargo run -p comanche -- fort-rucker
cargo run -p comanche -- render C1M1 ../work/c1m1-frames
cargo run -p comanche -- debug-flight C1M1
```

## Training Flights

| Stem | Mission |
|---|---|
| `C1M1` | Fort Rucker |
| `C1M2` | Ground Attack |
| `C1M3` | Air Combat |
| `C1M4` | Artillery Spotting |
| `C1M5` | Graduation Day |
| `C1M6` | Free Flight |

## Silver Operations

### Gallant Venture

| Stem | Mission |
|---|---|
| `C2M1` | Haystack |
| `C2M2` | Triple Play |
| `C2M3` | Hamel Lane |
| `C2M4` | Showdown |
| `C2M5` | Saving Grace |
| `C2M6` | Nightwing |
| `C2M7` | Onslaught |
| `C2M8` | Checkmate |

### Frozen Friendship

| Stem | Mission |
|---|---|
| `C3M1` | Ambush Alley |
| `C3M2` | Stormfront |
| `C3M3` | Ice Box |
| `C3M4` | Ghost Train |
| `C3M5` | Scalpel |
| `C3M6` | Spetsnaz |
| `C3M7` | Cold Warriors |
| `C3M8` | Tunnel Vision |

### Firm Resolve

| Stem | Mission |
|---|---|
| `C4M1` | Bastion |
| `C4M2` | Tsunami |
| `C4M3` | Vanguard |
| `C4M4` | Easy Money |
| `C4M5` | Making the Grade |
| `C4M6` | Sucker Punch |
| `C4M7` | Boy's Night Out |
| `C4M8` | Red Tide |

### Desert Endeavor

| Stem | Mission |
|---|---|
| `C5M1` | Guidelines |
| `C5M2` | Blackout |
| `C5M3` | Icarus |
| `C5M4` | Interstate |
| `C5M5` | Bloodhound |
| `C5M6` | NBC Express |
| `C5M7` | Big Al's Place |
| `C5M8` | Hail Mary |

## Gold Operations

### Swift Justice

| Stem | Mission |
|---|---|
| `C6M1` | Delta Patrol |
| `C6M2` | Recon |
| `C6M3` | Convoy |
| `C6M4` | Embargo |
| `C6M5` | Pathfinder |
| `C6M6` | Eagle Eye |
| `C6M7` | Security |
| `C6M8` | Wrecking Crew |

### Providence

| Stem | Mission |
|---|---|
| `C7M1` | Bird's Nest |
| `C7M2` | Goldmine |
| `C7M3` | Sneak Peek |
| `C7M4` | Drawbridge |
| `C7M5` | Stockpile |
| `C7M6` | Roadkill |
| `C7M7` | Sledge Hammer |
| `C7M8` | Loose Ends |

### Far Reach

| Stem | Mission |
|---|---|
| `C8M1` | Home Free |
| `C8M2` | Roadblock |
| `C8M3` | Checkpoint |
| `C8M4` | Campfire |
| `C8M5` | Blinding Light |
| `C8M6` | Border Guard |
| `C8M7` | Matchbox |
| `C8M8` | House Call |

### Kingpin

| Stem | Mission |
|---|---|
| `C9M1` | Lifeguard |
| `C9M2` | Intruder |
| `C9M3` | Sentry |
| `C9M4` | Time Out |
| `C9M5` | Crackdown |
| `C9M6` | Hurricane |
| `C9M7` | Clean Up |
| `C9M8` | Flashpoint |

### Southern Star

| Stem | Mission |
|---|---|
| `C0M1` | Gator Bait |
| `C0M2` | Brick Wall |
| `C0M3` | Liberation |
| `C0M4` | Shell Game |
| `C0M5` | King Of The Road |
| `C0M6` | Shore Patrol |
| `C0M7` | Leviathan |
| `C0M8` | Main Event |

## Special Operations - Operation Elva

| Stem | Mission |
|---|---|
| `C1M0` | Destroy Air Defense |
| `C2M0` | Close Air Support |
| `C3M0` | Zone Recon |
| `C4M0` | Attack Airfield |
| `C5M0` | Logistics Strike |
| `C6M0` | Search and Rescue |

## Multiplayer War Games

| Stem | Mission |
|---|---|
| `MP01` | Red Rock Mesa |
| `MP02` | Cool Desert Night |
| `MP03` | Snow Island |
| `MP04` | Meadow Land |
| `MP06` | Storm Troopers |
| `MP07` | River Runner |
| `MP08` | Frozen Free-For-All |
| `MP09` | Wild Wetlands |

## Validation Targets

| Priority | Stem | Reason |
|---|---|---|
| Primary | `C1M1` | First training flight, instructor-driven Fort Rucker mission |
| Renderer/object regression | `MP01` | Simple multiplayer terrain package |
| Campaign regression | `C0M1` | First Southern Star combat mission |

`C0M1` is not Fort Rucker. Fort Rucker is `C1M1`.
