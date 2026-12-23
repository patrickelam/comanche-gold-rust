//! UDP binding and datagram routing methods on [`Lobby`]. Input and resync
//! datagrams use sequence-validated epoch recovery.

use super::*;

impl Lobby {
    /// Validate a `UDP_BIND` token against the joined player and, on success,
    /// map the sender's address to this slot. Re-binding moves the address:
    /// any other slot still pointing at it is released so a re-joined client
    /// cannot receive two slots' world streams.
    pub(super) fn bind_udp(&self, slot: u8, token: u64, peer_addr: SocketAddr) -> bool {
        let token_valid = self
            .players
            .lock()
            .unwrap()
            .get(slot as usize)
            .and_then(|slot_state| slot_state.as_ref())
            .map(|player| player.udp_token != 0 && player.udp_token == token)
            .unwrap_or(false);
        if !token_valid {
            return false;
        }
        let mut addrs = self.udp_addrs.lock().unwrap();
        let stale: Vec<u8> = addrs
            .iter()
            .filter(|entry| *entry.1 == peer_addr && *entry.0 != slot)
            .map(|entry| *entry.0)
            .collect();
        for stale_slot in stale {
            addrs.remove(&stale_slot);
        }
        addrs.insert(slot, peer_addr);
        true
    }

    /// Whether `addr` is still the bound UDP address for `slot`.
    pub(super) fn udp_addr_is(&self, slot: u8, peer_addr: SocketAddr) -> bool {
        self.udp_addrs.lock().unwrap().get(&slot) == Some(&peer_addr)
    }

    /// One datagram routed to this lobby+slot. Input is latency-critical and
    /// naturally rate-limited by the client; duplicates/reordering are resolved
    /// by input sequence inside the epoch. Resync is idempotent control
    /// traffic and is explicitly allowed on either transport.
    pub(super) fn handle_udp_frame(&self, slot: u8, frame: &Frame) {
        match frame.ty {
            ty::INPUT => self.handle_input(slot, &frame.payload),
            ty::RESYNC_REQ => self.handle_resync_req(slot, &frame.payload),
            _ => {}
        }
    }
}
