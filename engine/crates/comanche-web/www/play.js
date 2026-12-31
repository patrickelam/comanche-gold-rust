// Browser bootstrap for the Comanche Gold wasm client.
//
// This page owns everything asynchronous and persistent; the wasm module
// receives a finished install byte set exactly once and then owns the
// canvas. Nothing here ever leaves the browser: the file picker reads
// local files into memory, and the optional dev-fetch mode only exists
// for same-origin local testing.

import init, { boot_game } from './comanche.js';

// Diagnostics are the whole point of the early bring-up: wasm panics and
// unhandled promise rejections otherwise vanish into a devtools console
// that automated testing cannot read. Everything lands in a global array
// and (while the boot chrome exists) in the error line.
window.__bootErrors = [];
function recordError(kind, text) {
  window.__bootErrors.push(`${kind}: ${text}`);
  const el = document.getElementById('error');
  if (el) {
    el.textContent = window.__bootErrors.join('\n');
  }
  console.error(kind, text);
}
window.addEventListener('error', (event) => {
  recordError('error', `${event.message} at ${event.filename}:${event.lineno}`);
});
window.addEventListener('unhandledrejection', (event) => {
  recordError('unhandledrejection', String(event.reason && event.reason.stack || event.reason));
});
// Rust panics are reported by console_error_panic_hook through
// console.error rather than as window error events, so the console stream
// itself is mirrored into the diagnostics array.
for (const method of ['error', 'warn']) {
  const original = console[method].bind(console);
  console[method] = (...args) => {
    window.__bootErrors.push(`console.${method}: ` + args.map(String).join(' '));
    original(...args);
  };
}

const statusEl = document.getElementById('status');
const errorEl = document.getElementById('error');
const launchButton = document.getElementById('launch');
const filesInput = document.getElementById('files');

// The picker is per-slot rather than one multi-select: each row owns one
// logical install file, keyed by the fixed name the engine resolves
// (the soundfont is always presented to the engine as soundfont.sf2
// regardless of the source file's name). Optional slots may stay empty.
const REQUIRED_SLOTS = ['Cgold.pff', 'Resource.pff'];
const SLOT_NAMES = [...REQUIRED_SLOTS, 'Kdv.pff', 'soundfont.sf2'];
const slotEntries = new Map();
let activeSlot = null;

function slotStateEl(slot) {
  return document.getElementById(`state-${slot}`);
}

function updateLaunchState() {
  const ready = REQUIRED_SLOTS.every((slot) => slotEntries.has(slot));
  launchButton.disabled = !ready;
}

function entriesFromSlots() {
  // Order matters not at all to the engine (archives are routed by name),
  // but a stable order keeps diagnostics reproducible.
  return SLOT_NAMES.filter((slot) => slotEntries.has(slot))
    .map((slot) => slotEntries.get(slot));
}

// Persistence layer. The browser owes the engine two durable stores:
// `assets` holds the install files themselves so the picker is a
// first-run step rather than a per-visit tax, and `state` mirrors the
// mutable host files the engine writes (roster, preferences, config),
// keyed by the same path strings the engine's mirror uses. IndexedDB is
// async and the engine is synchronous, which is why all of this lives
// here at the bootstrap edge instead of inside the game.
function openStore() {
  return new Promise((resolve, reject) => {
    const request = indexedDB.open('comanche-gold', 1);
    request.onupgradeneeded = () => {
      const db = request.result;
      if (!db.objectStoreNames.contains('assets')) {
        db.createObjectStore('assets');
      }
      if (!db.objectStoreNames.contains('state')) {
        db.createObjectStore('state');
      }
    };
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

function idbPut(db, store, key, value) {
  return new Promise((resolve, reject) => {
    const tx = db.transaction(store, 'readwrite');
    tx.objectStore(store).put(value, key);
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
  });
}

function idbGet(db, store, key) {
  return new Promise((resolve, reject) => {
    const request = db.transaction(store, 'readonly').objectStore(store).get(key);
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

function idbGetAll(db, store) {
  return new Promise((resolve, reject) => {
    const tx = db.transaction(store, 'readonly');
    const objectStore = tx.objectStore(store);
    const keysRequest = objectStore.getAllKeys();
    const valuesRequest = objectStore.getAll();
    tx.oncomplete = () => {
      resolve(keysRequest.result.map((key, index) => ({
        name: String(key),
        data: valuesRequest.result[index],
      })));
    };
    tx.onerror = () => reject(tx.error);
  });
}

// The engine calls this on every state-file write. Fire-and-forget is
// deliberate: the in-memory mirror is the session's source of truth and
// persistence is opportunistic, exactly the oracle's own model. The db
// handle arrives via closure assignment before boot.
let stateDb = null;
window.__comanchePersistState = (path, bytes) => {
  if (!stateDb) {
    return;
  }
  const copy = new Uint8Array(bytes);
  idbPut(stateDb, 'state', path, copy).catch((error) => {
    console.warn('state writeback failed for', path, error);
  });
};

function setStatus(text) {
  statusEl.textContent = text;
}

function setError(text) {
  errorEl.textContent = text;
}

function describeSlot(slot, originalName, byteLength) {
  const el = slotStateEl(slot);
  if (!el) {
    return;
  }
  const mb = (byteLength / (1024 * 1024)).toFixed(1);
  el.textContent = slot === originalName
    ? `${mb} MB`
    : `${originalName} — ${mb} MB`;
  el.classList.add('ready');
}

async function readPickedFile(file) {
  const buffer = await file.arrayBuffer();
  return new Uint8Array(buffer);
}

function launch(entries, stateEntries) {
  // The game takes over the whole page; the boot chrome is removed before
  // entry because boot_game never returns on success. wasm-bindgen
  // converts a returned Err into a thrown exception, as does a Rust
  // panic - either way the error surface is the console plus whatever
  // we can still show here.
  document.getElementById('boot').remove();
  try {
    boot_game(entries, stateEntries);
  } catch (error) {
    // winit's browser event loop may unwind by throwing internally; only
    // genuine boot failures surface here synchronously, so rethrow for
    // the console and restore minimal diagnostics.
    console.error('boot_game threw:', error);
    throw error;
  }
}

async function main() {
  setStatus('loading wasm module…');
  await init();

  // Persistence best-effort from here on: a browser with IndexedDB
  // disabled still plays, it just forgets everything at the end of the
  // session, exactly like the pre-persistence builds.
  let db = null;
  let stateEntries = [];
  try {
    db = await openStore();
    stateDb = db;
    stateEntries = await idbGetAll(db, 'state');
    if (navigator.storage && navigator.storage.persist) {
      navigator.storage.persist().catch(() => {});
    }
  } catch (error) {
    console.warn('IndexedDB unavailable, session-only persistence:', error);
  }

  // A returning visitor already gave us their install: the stored files
  // fill their slots and the pickers become replacement paths rather
  // than a gate.
  if (db) {
    try {
      const storedAssets = await idbGetAll(db, 'assets');
      for (const entry of storedAssets) {
        if (!SLOT_NAMES.includes(entry.name)) {
          continue;
        }
        slotEntries.set(entry.name, { name: entry.name, data: entry.data });
        describeSlot(entry.name, entry.name, entry.data.byteLength);
      }
      updateLaunchState();
    } catch (error) {
      console.warn('stored asset read failed:', error);
    }
  }
  setStatus('');

  for (const button of document.querySelectorAll('button.pick')) {
    button.addEventListener('click', () => {
      activeSlot = button.dataset.slot;
      filesInput.value = '';
      filesInput.click();
    });
  }
  filesInput.addEventListener('change', async () => {
    if (!activeSlot || !filesInput.files || filesInput.files.length === 0) {
      return;
    }
    const slot = activeSlot;
    const file = filesInput.files[0];
    setStatus(`reading ${file.name}…`);
    setError('');
    try {
      const data = await readPickedFile(file);
      slotEntries.set(slot, { name: slot, data });
      describeSlot(slot, file.name, data.byteLength);
      updateLaunchState();
      if (db) {
        setStatus(`storing ${slot}…`);
        await idbPut(db, 'assets', slot, data);
      }
      setStatus('');
    } catch (error) {
      setError(`failed to read ${file.name}: ${error}`);
      setStatus('');
    }
  });
  launchButton.addEventListener('click', () => {
    const entries = entriesFromSlots();
    if (entries.length > 0) {
      launch(entries, stateEntries);
    }
  });

  // Development escape hatch: ?dev-assets=<url-prefix> fetches the retail
  // archives over same-origin HTTP instead of requiring the picker. This
  // exists for the local test loop, where a static server hosts both the
  // page and a game install; it is meaningless for any deployed copy,
  // which must never serve the copyrighted assets.
  const params = new URLSearchParams(location.search);
  const devPrefix = params.get('dev-assets');
  if (devPrefix !== null) {
    const names = ['Cgold.pff', 'Resource.pff', 'Kdv.pff'];
    setStatus('dev-fetching archives…');
    try {
      const entries = [];
      for (const name of names) {
        const response = await fetch(devPrefix + name);
        if (!response.ok) {
          if (name !== 'Kdv.pff') {
            throw new Error(`${name}: HTTP ${response.status}`);
          }
          continue;
        }
        const buffer = await response.arrayBuffer();
        entries.push({ name, data: new Uint8Array(buffer) });
        setStatus(`dev-fetching archives… ${name} done`);
      }
      launch(entries, stateEntries);
    } catch (error) {
      setError(`dev-assets fetch failed: ${error.message || error}`);
      setStatus('');
    }
  }
}

main().catch((error) => setError(`boot failed: ${error.message || error}`));
