//! Browser entry point for the Comanche Gold wasm client.
//!
//! The JS bootstrap owns everything asynchronous and persistent (upload UX,
//! IndexedDB, quota handling); this crate receives the finished install
//! byte set exactly once, builds the in-memory asset stack, and launches
//! the same menu frontend the native binary runs. Multiplayer is not
//! compiled out of the library - it is unreachable because the menu
//! capability flag hides it - so the spectate path stays open.

use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    /// JS-side durable writeback supplied by the page bootstrap: one state
    /// file write as `(path, bytes)`. Fire-and-forget - the mirror inside
    /// the engine is the synchronous source of truth, this only reaches
    /// IndexedDB behind it.
    #[wasm_bindgen(js_namespace = window, js_name = __comanchePersistState)]
    fn persist_state(path: &str, bytes: js_sys::Uint8Array);
}

fn entries_to_pairs(entries: &js_sys::Array) -> Result<Vec<(String, Vec<u8>)>, JsValue> {
    let mut files = Vec::new();
    for index in 0..entries.length() {
        let entry = entries.get(index);
        let name = js_sys::Reflect::get(&entry, &JsValue::from_str("name"))
            .ok()
            .and_then(|value| value.as_string())
            .ok_or_else(|| JsValue::from_str("boot entries need {name, data}"))?;
        let data_value = js_sys::Reflect::get(&entry, &JsValue::from_str("data"))
            .map_err(|_| JsValue::from_str("boot entries need {name, data}"))?;
        let data = js_sys::Uint8Array::new(&data_value).to_vec();
        files.push((name, data));
    }
    Ok(files)
}

/// Launch the game with a fully supplied install.
///
/// `entries` is a JS array of `{name, data}` objects where `data` is a
/// `Uint8Array`. The two essential retail archives (Cgold.pff,
/// Resource.pff) must be present or this returns an error string before
/// anything starts; Kdv.pff absence only costs cinematics. `state` is the
/// same shape carrying the persisted host files (roster, preferences,
/// config) the bootstrap read out of IndexedDB; an empty array simply
/// boots the clean-slate defaults. On success this function never returns:
/// the winit browser backend registers its event handlers and the game
/// owns the canvas from then on.
#[wasm_bindgen]
pub fn boot_game(entries: js_sys::Array, state: js_sys::Array) -> Result<(), JsValue> {
    console_error_panic_hook::set_once();
    let files = entries_to_pairs(&entries)?;
    let state_entries = entries_to_pairs(&state)?;
    let (assets, missing) = comanche::asset_stack::build_vfs_memory(files);
    let essential_missing: Vec<_> = missing
        .iter()
        .filter(|label| **label != "Kdv.pff")
        .collect();
    if !essential_missing.is_empty() {
        return Err(JsValue::from_str(&format!(
            "incomplete install: missing {}",
            essential_missing
                .iter()
                .map(|label| **label)
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    // Mutable host state (roster, preferences, config) lives in the
    // engine's memory mirror: seeded here from the bootstrap's IndexedDB
    // read, written back through the JS hook on every engine write. The
    // game directory path itself is inert on wasm - it is only a key
    // prefix into the mirror - but it must match what the bootstrap uses
    // when it persists, which is why the mirror keys are plain path
    // strings rather than an abstract namespace.
    // The mirror and writeback exist only on wasm (native storage is a
    // std::fs passthrough that needs neither); the gates also keep this
    // crate's host-target test build compiling, since the functions are
    // wasm-gated inside comanche::storage.
    #[cfg(target_arch = "wasm32")]
    {
        comanche::storage::seed_mirror(state_entries);
        comanche::storage::set_writeback_hook(Box::new(|path, bytes| {
            persist_state(path, js_sys::Uint8Array::from(bytes));
        }));
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = state_entries;
    comanche::menu_app::menu(assets, std::path::PathBuf::from("."));
    Ok(())
}
