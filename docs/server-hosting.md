# Server hosting

`cg-server` exposes two planes:

- **Game protocol:** TCP and UDP port `7777`.
- **Admin/editor/MCP:** HTTP, WebSocket, and MCP on port `8080`.

The game protocol is plaintext. It has no transport encryption or player-account authentication; the server is authoritative for simulation, but the wire is not a secrecy or anti-cheat boundary. Use a VPN/overlay for private sessions, or accept that game traffic is observable. Lobby passwords are never sent; the join-auth handshake proves knowledge of the password, but the proof can still be guessed offline, so use strong unique lobby passwords.

## Admin interface

The admin interface defaults to `127.0.0.1:8080` and does not provide TLS. For remote administration, keep it on a trusted network/VPN or terminate HTTPS in a reverse proxy.

The proxy must:

- support WebSocket upgrades for `/ws/lobbies` and `/ws/editor/:mission_id`;
- preserve the public `Host` header so the server's same-origin browser checks pass;
- keep port `8080` private to the proxy/server rather than publishing it directly.

Pass `--secure-cookies` only when HTTPS is terminated in front of the server. It marks the session cookie `Secure` and emits HSTS. Do not enable it for direct plain-HTTP local access: browsers will not send a `Secure` cookie over plain HTTP, so the login session will not persist.

`CG_SERVER_ADMIN_PASSWORD` optionally enables admin authentication. When set, it must be at least eight characters, is hashed into process memory rather than written to `server.json`, and supplies the admin credential for the lifetime of that process. When unset or empty, startup proceeds with admin authentication disabled: the admin REST API, WebSockets, settings, archive upload, and token administration are unauthenticated. There is no interactive password-claim flow, and a legacy `admin_password_hash` in `server.json` is ignored and removed when the state file is loaded. The environment value remains visible through normal environment/process inspection, so prefer Docker, Kubernetes, or another secret manager's protected injection rather than putting it in a shell history or committed file. MCP clients still authenticate with scoped Bearer tokens created in the admin UI; those tokens can be created by anyone able to reach the admin plane while authentication is disabled.

The persistent data directory contains session/token hashes, the audit log, and edited missions. Protect that volume or directory with normal host permissions; do not publish it through an unrelated web server.

## Docker

Use [`server/docker-compose.yml`](../server/docker-compose.yml) as the local-development deployment. The image runs as a non-root user, mounts `/assets` read-only, keeps `/data` as the only persistent application volume, and the checked-in compose file adds a read-only root filesystem, bounded `/tmp`, dropped capabilities, `no-new-privileges`, and a PID limit.

A minimal published-image service definition looks like this:

```yaml
services:
  cg-server:
    image: ghcr.io/patrickelam/comanche-gold-rust/cg-server:latest
    environment:
      CG_SERVER_ADMIN_PASSWORD: ${CG_SERVER_ADMIN_PASSWORD-}
    ports:
      - "8080:8080/tcp"   # keep private to the proxy/server; do not publish directly
      - "7777:7777/tcp"
      - "7777:7777/udp"
    volumes:
      - ./assets:/assets:ro        # contains Cgold.pff and Resource.pff
      - cg-data:/data
    restart: unless-stopped

volumes:
  cg-data:
```

This is the minimum service shape, not a hardened production file. For local development, prefer the checked-in compose file; for public exposure, apply the admin-interface rules above.
