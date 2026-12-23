//! JSON wire conversion for [`GameplayTuning`] profiles. Lobby modifiers
//! carry the profile at `modifiers.tuning`; the admin API parses the same
//! shape back into a validated profile.

use cg_core::sim::{weapon_toggle, GameplayTuning, GroupTuning, TuningSide};

/// Serialize a [`GameplayTuning`] profile to the wire shape clients parse
/// at `modifiers.tuning`: `{player|allies|enemies: {health, range, ammo,
/// weapons[]}}` with weapon bits spelled as stable tokens. Stock groups
/// still serialize explicitly — the profile is only ever emitted when the
/// lobby's effective profile is non-stock, so every field shown is the
/// admin's actual choice.
pub fn gameplay_tuning_to_json(tuning: &GameplayTuning) -> serde_json::Value {
    let group = |group_tuning: &GroupTuning| {
        serde_json::json!({
            "health": group_tuning.health_percent,
            "range": group_tuning.range_percent,
            "ammo": group_tuning.ammo_percent,
            "weapons": weapon_toggle::NAMES
                .iter()
                .filter(|(weapon_bit, _)| group_tuning.disabled_weapons & weapon_bit != 0)
                .map(|(_, name)| *name)
                .collect::<Vec<_>>(),
        })
    };
    serde_json::json!({
        "player": group(&tuning.player),
        "allies": group(&tuning.allies),
        "enemies": group(&tuning.enemies),
        "enemy_count": tuning.enemy_count_percent,
    })
}

/// Parse the admin-panel `gameplay_tuning` payload into a validated
/// [`GameplayTuning`]. Absent fields resolve to stock; every present value
/// must satisfy the same bounds the client enforces at START, so an
/// invalid edit is rejected here rather than locked into a desyncing
/// epoch.
pub fn gameplay_tuning_from_json(tuning_json: &serde_json::Value) -> Result<GameplayTuning, String> {    if !tuning_json.is_object() {
        return Err("gameplay_tuning must be an object".into());
    }
    let percent_field = |group_json: &serde_json::Value, key: &str| -> Result<u16, String> {
        match group_json.get(key) {
            None | Some(serde_json::Value::Null) => Ok(100),
            Some(value) => value
                .as_u64()
                .and_then(|raw| u16::try_from(raw).ok())
                .ok_or_else(|| format!("gameplay_tuning.{key} must be an integer")),
        }
    };
    let mut tuning = GameplayTuning::stock();
    for side in TuningSide::ALL {
        let side_json = &tuning_json[side.name()];
        if side_json.is_null() {
            continue;
        }
        if !side_json.is_object() {
            return Err(format!("gameplay_tuning.{} must be an object", side.name()));
        }
        let mut disabled_weapons = 0u8;
        match side_json.get("weapons") {
            None | Some(serde_json::Value::Null) => {}
            Some(serde_json::Value::Array(entries)) => {
                for entry in entries {
                    let token = entry.as_str().ok_or_else(|| {
                        format!("gameplay_tuning.{}.weapons entries must be strings", side.name())
                    })?;
                    let weapon_bit = weapon_toggle::bit_for_name(token).ok_or_else(|| {
                        format!("gameplay_tuning.{}.weapons unknown token {token:?}", side.name())
                    })?;
                    disabled_weapons |= weapon_bit;
                }
            }
            Some(_) => {
                return Err(format!("gameplay_tuning.{}.weapons must be an array", side.name()))
            }
        }
        *tuning.group_mut(side) = GroupTuning {
            health_percent: percent_field(side_json, "health")?,
            range_percent: percent_field(side_json, "range")?,
            ammo_percent: percent_field(side_json, "ammo")?,
            disabled_weapons,
        };
    }
    tuning.enemy_count_percent = percent_field(tuning_json, "enemy_count")?;
    if !tuning.is_valid() {
        return Err(
            "gameplay_tuning fails bounds validation (health/range/enemy_count 25-400 step 25, ammo 0-400 step 25)"
                .into(),
        );
    }
    Ok(tuning)
}

/// Parse an optional tuning payload and normalize stock to `None`. This is
/// the shape used by creation-time defaults: absent/null means no explicit
/// profile, while a complete stock profile is an explicit stock selection.
pub fn gameplay_tuning_option_from_json(
    tuning_json: Option<&serde_json::Value>,
) -> Result<Option<GameplayTuning>, String> {
    let Some(tuning_json) = tuning_json else {
        return Ok(None);
    };
    if tuning_json.is_null() {
        return Ok(None);
    }
    let tuning = gameplay_tuning_from_json(tuning_json)?;
    Ok((!tuning.is_stock()).then_some(tuning))
}
