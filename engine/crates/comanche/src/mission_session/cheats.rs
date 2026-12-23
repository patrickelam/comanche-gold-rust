use super::*;

pub(crate) use crate::input::oracle_scan_ascii as cheat_key_ascii;

/// Exact retail cheat-string table records with nonzero command tags. The
/// display string is the message copied back over the input line by matcher
/// 004c1fa1. This is a finite phrase table, not a general console parser.
pub(crate) fn oracle_cheat_phrase(text: &str) -> Option<(u8, &'static str)> {
    let tag = match text {
        "fixme" => 1,
        "loadme" => 2,
        "pigsoink" => 3,
        "imacow" | "ubbercow" | "\u{fc}bbercow" => 4,
        "imarat" | "ubberrat" | "\u{fc}bberrat" => 5,
        "harmony" => 6,
        "6969" | "cheat=mercenary" => 7,
        _ => return None,
    };
    oracle_cheat_tag_message(tag).map(|message| (tag, message))
}

/// The feedback string matcher 004c1fa1 copies back over the input line for
/// one accepted command tag. Shared by the typed phrase path and the
/// host-only escape-menu cheat rows so both show identical text.
pub(crate) fn oracle_cheat_tag_message(tag: u8) -> Option<&'static str> {
    match tag {
        1 => Some("Cheat - Fix Damage!"),
        2 => Some("Cheat - Reload!"),
        3 => Some("Cheat - Maximum Overkill!"),
        4 => Some("Cheat - Freeze Time!"),
        5 => Some("Cheat - Invisible!"),
        6 => Some("Cheat - GPS Hellfires!"),
        7 => Some("Cheat - Mercenary!"),
        _ => None,
    }
}

impl MissionSession {
    /// Apply the object-controller half of one accepted oracle cheat tag.
    /// Tags whose consumers have no cg-core analogue yet still count as
    /// accepted cheats; this method reports only whether a state effect was
    /// implemented rather than silently pretending those consumers exist.
    fn apply_cheat_tag(&mut self, tag: u8) -> bool {
        match tag {
            1 => {
                let Some(player) = self.sim.player.and_then(|id| self.sim.objects.get_mut(id))
                else {
                    return false;
                };
                player.hull = self.player_initial_hp;
                // The oracle tag-1 block copies the initial hitpoint lane
                // back over current hull and writes all six subsystem health
                // lanes to ten. It does not clear the victim's accumulated-
                // damage cell used by INTACT triggers.
                player.dynamics.rotor_health = 10;
                player.dynamics.engine_health = 10;
                player.dynamics.avionics_health = 10;
                player.dynamics.armament_health = 10;
                player.dynamics.stability_health = 10;
                player.dynamics.gear_health = 10;
                true
            }
            2 => {
                // 004ab7b3..004ab7fa: cannon reloads through the dword lane;
                // every other written player lane is a byte. Artillery and
                // Sidewinders are reloaded, but the wingman-command lane has
                // no per-aircraft cell and is not part of the oracle block.
                let capacity = self.sim.weapon_capacity;
                self.sim.weapons.cannon = capacity.cannon;
                self.sim.weapons.rockets = capacity.rockets as u8 as i64;
                self.sim.weapons.stingers = capacity.stingers as u8 as i64;
                self.sim.weapons.hellfires = capacity.hellfires as u8 as i64;
                self.sim.weapons.artillery = capacity.artillery as u8 as i64;
                self.sim.weapons.sidewinders = capacity.sidewinders as u8 as i64;
                true
            }
            3 => {
                // 004ab804..004ab833 writes 5000 through the cannon dword
                // lane and 0x63 through the five byte ammunition lanes. The
                // byte-width write is the whole observable effect; there is
                // no wingman-lane store.
                self.sim.weapons.cannon = 5000;
                self.sim.weapons.rockets = 99;
                self.sim.weapons.stingers = 99;
                self.sim.weapons.hellfires = 99;
                self.sim.weapons.artillery = 99;
                self.sim.weapons.sidewinders = 99;
                true
            }
            4 => {
                // caseD's cheat dispatch writes DAT_00449b34 = 0xe10. The
                // object-frame consumer decrements it and truncates behavior
                // vectors to oracle slots 0..10 while the count remains live.
                self.sim.request_universe_freeze();
                true
            }
            5 => {
                // caseD writes the owner object's DAT_004aa2d0 lane to 900;
                // cg-core exposes the same deferred boundary used by packed
                // control command tag 5.
                self.sim.request_signature_suppression();
                true
            }
            6 => {
                // 004ab863..004ab874 writes ten through the Sidewinder byte
                // lane and ten into mission-default dword DAT_0042e1e8 - the
                // same mission count reloaded by tag 2. The retail "GPS
                // Hellfires!" feedback therefore names the perceived effect,
                // but the byte-exact stores are the Sidewinder lanes.
                self.sim.weapons.sidewinders = 10;
                self.sim.weapon_capacity.sidewinders = 10;
                true
            }
            7 => {
                for (_, object) in self.sim.objects.iter_mut_indexed() {
                    if object.flags & cg_core::object_flags::BAD_TEAM_GOOD_TARGET != 0 {
                        object.flags |= cg_core::object_flags::GOOD_TEAM_BAD_TARGET;
                    }
                }
                true
            }
            _ => false,
        }
    }

    /// Commit one accepted fixed phrase exactly like 004c1fa1: the display
    /// string replaces the line, the command counter increments, and the tag
    /// is injected. Unlike the oracle's raw-byte table, unsupported high-byte
    /// keyboard aliases are accepted as Unicode text for host convenience.
    pub(crate) fn accept_cheat_entry(&mut self, text: &str) -> bool {
        // 004c1fa1's first instruction rejects the entire fixed phrase
        // matcher when mission-type byte DAT_00436221 is exactly one (the
        // melee type). The chat line still opens and closes normally; only
        // matching/feedback/command injection are suppressed.
        if self.mission_type_byte == 1 {
            return false;
        }
        // The final three retail records have b1=0 and b2=9. They are wingman
        // command posts, not score-invalidating cheat commands: matcher
        // 004c1fa1 increments DAT_004be5fc only on the nonzero b1 path.
        let wingman_kill_message = match text {
            "x666" => Some("Die Team Mate!"),
            "die team mate!" => Some("die team mate!"),
            "die wingman!" => Some("die wingman!"),
            _ => None,
        };
        if let Some(message) = wingman_kill_message {
            self.sim.post_wingman_order(9);
            self.message = Some((message.to_string(), 900));
            return true;
        }
        let Some((tag, message)) = oracle_cheat_phrase(text) else {
            return false;
        };
        self.accept_oracle_cheat(tag, message);
        true
    }

    /// Commit one accepted score-invalidating cheat: the oracle matcher
    /// increments DAT_004be5fc, copies the feedback string over the line,
    /// and injects the command tag. Shared by the typed chat-line path and
    /// the host-only escape-menu cheat rows. The countdown cheats (freeze
    /// time 4, invisibility 5) write binary sim lanes in this engine - the
    /// oracle decay is deliberately absent - so one activation lasts the
    /// rest of the mission regardless of how it arrived.
    pub(crate) fn accept_oracle_cheat(&mut self, tag: u8, message: &'static str) {
        self.cheat_counter = self.cheat_counter.wrapping_add(1);
        self.message = Some((message.to_string(), 900));
        self.apply_cheat_tag(tag);
    }

    /// Host-only toggleable cheat rows (BAR0 CHEATS). Engaging runs the
    /// identical accepted-cheat path as the typed phrase - the countdown
    /// cheats write binary sim lanes, so menu and typed activation are the
    /// same persistent per-mission state. Disengaging cancels the effect
    /// immediately without a further counter increment (the score was
    /// already invalidated when it was engaged); the OFF feedback strings
    /// are host-invented - the oracle has no cancel edge and no strings
    /// for one.
    pub(crate) fn apply_toggle_cheat(&mut self, tag: u8) {
        if self.mission_type_byte == 1 {
            return;
        }
        match tag {
            4 => {
                if self.sim.universe_freeze_countdown() != 0 {
                    self.sim.cancel_universe_freeze();
                    self.message = Some(("Cheat - Freeze Time OFF!".to_string(), 900));
                } else {
                    self.accept_oracle_cheat(4, "Cheat - Freeze Time!");
                }
            }
            5 => {
                if self.sim.signature_suppression_countdown() != 0 {
                    self.sim.cancel_signature_suppression();
                    self.message = Some(("Cheat - Invisible OFF!".to_string(), 900));
                } else {
                    self.accept_oracle_cheat(5, "Cheat - Invisible!");
                }
            }
            7 => {
                if self.cheat_mercenary_active {
                    // Approximate inverse of the oracle tag-7 scan: clear the
                    // good-team bit from dual-flagged objects. Objects the
                    // mission spawned already dual-flagged would lose 0x80 -
                    // none exist in practice, and objects spawned after the
                    // engaging scan never received the bit either way.
                    for (_, object) in self.sim.objects.iter_mut_indexed() {
                        if (object.flags & cg_core::object_flags::TEAM_TAGS) == cg_core::object_flags::TEAM_TAGS {
                            object.flags &= !cg_core::object_flags::GOOD_TEAM_BAD_TARGET;
                        }
                    }
                    self.cheat_mercenary_active = false;
                    self.message = Some(("Cheat - Mercenary OFF!".to_string(), 900));
                } else {
                    self.accept_oracle_cheat(7, "Cheat - Mercenary!");
                    self.cheat_mercenary_active = true;
                }
            }
            _ => {}
        }
    }
}
