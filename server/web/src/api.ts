// REST + WebSocket client for the cg-server API (spec §4.4).

import type {
  AuditEntry,
  CatalogMission,
  CatalogTerrain,
  CatalogUnit,
  EditDiff,
  LobbyPlayers,
  LobbyState,
  MissionDocument,
  MissionInfo,
  ServerSettings,
  SetupStatus,
  TokenInfo,
  ValidationReport,
} from "./types";

async function apiRequest<T>(path: string, init?: RequestInit): Promise<T> {
  const response = await fetch(path, {
    credentials: "same-origin",
    headers: init?.body ? { "Content-Type": "application/json" } : undefined,
    ...init,
  });
  if (!response.ok) {
    let message = `${response.status}`;
    try {
      const errorPayload = await response.json();
      if (errorPayload?.error) message = errorPayload.error;
    } catch {
      /* non-json */
    }
    throw new ApiError(response.status, message);
  }
  const contentType = response.headers.get("content-type") ?? "";
  if (contentType.includes("application/json")) return (await response.json()) as T;
  return (await response.blob()) as T;
}

export class ApiError extends Error {
  status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

export const api = {
  health: () => apiRequest<{ ok: boolean; mode: string; assets: boolean }>("/api/health"),
  setupStatus: () => apiRequest<SetupStatus>("/api/setup/status"),
  setup: (password: string) => apiRequest("/api/setup", { method: "POST", body: JSON.stringify({ password }) }),
  uploadAsset: async (name: "cgold" | "resource", file: File) => {
    const response = await fetch(`/api/setup/assets/${name}`, {
      method: "POST",
      body: await file.arrayBuffer(),
      credentials: "same-origin",
    });
    if (!response.ok) throw new ApiError(response.status, (await response.json().catch(() => ({})))?.error ?? "upload failed");
    return response.json();
  },
  login: (password: string) => apiRequest("/api/auth/login", { method: "POST", body: JSON.stringify({ password }) }),
  logout: () => apiRequest("/api/auth/logout", { method: "POST" }),
  me: () => apiRequest<{ ok: boolean; role: string }>("/api/auth/me"),

  tokens: () => apiRequest<{ tokens: TokenInfo[] }>("/api/tokens"),
  createToken: (label: string, scopes: string[]) =>
    apiRequest<{ id: number; token: string }>("/api/tokens", {
      method: "POST",
      body: JSON.stringify({ label, scopes }),
    }),
  revokeToken: (id: number) => apiRequest(`/api/tokens/${id}`, { method: "DELETE" }),

  catalogMissions: () => apiRequest<{ missions: CatalogMission[] }>("/api/catalog/missions"),
  catalogUnits: () => apiRequest<{ units: CatalogUnit[] }>("/api/catalog/units"),
  catalogTerrains: () => apiRequest<{ terrains: CatalogTerrain[] }>("/api/catalog/terrains"),
  terrainMapUrl: (stem: string, style?: "hillshade" | "depth") =>
    `/api/terrains/${encodeURIComponent(stem)}/map.png${style === "depth" ? "?style=depth" : ""}`,
  unitPreviewUrl: (
    stem: string,
    opts?: { terrain?: string; camo?: string; yaw?: number; pitch?: number; roll?: number },
  ) => {
    const queryParams = new URLSearchParams();
    if (opts?.terrain) queryParams.set("terrain", opts.terrain);
    if (opts?.camo) queryParams.set("camo", opts.camo);
    if (opts?.yaw !== undefined) queryParams.set("yaw", opts.yaw.toFixed(1));
    if (opts?.pitch !== undefined) queryParams.set("pitch", opts.pitch.toFixed(1));
    if (opts?.roll !== undefined) queryParams.set("roll", opts.roll.toFixed(1));
    const query = queryParams.toString();
    return `/api/units/${encodeURIComponent(stem)}/preview.png${query ? `?${query}` : ""}`;
  },

  missions: () => apiRequest<{ retail: CatalogMission[]; custom: MissionInfo[] }>("/api/missions"),
  createMission: (body: { stem?: string; title?: string; terrain?: string; clone?: string }) =>
    apiRequest<{ id: string }>("/api/missions", { method: "POST", body: JSON.stringify(body) }),
  getMission: (id: string) => apiRequest<MissionDocument>(`/api/missions/${encodeURIComponent(id)}`),
  putMission: (id: string, doc: MissionDocument) =>
    apiRequest<{ ok: boolean; id: string }>(`/api/missions/${encodeURIComponent(id)}`, { method: "PUT", body: JSON.stringify(doc) }),
  deleteMission: (id: string) => apiRequest(`/api/missions/${encodeURIComponent(id)}`, { method: "DELETE" }),
  missionOp: (id: string, op: Record<string, unknown>) =>
    apiRequest<{ diff: EditDiff; mission_id: string }>(`/api/missions/${encodeURIComponent(id)}/ops`, {
      method: "POST",
      body: JSON.stringify(op),
    }),
  validateMission: (id: string, simSmoke: boolean) =>
    apiRequest<ValidationReport>(`/api/missions/${encodeURIComponent(id)}/validate`, {
      method: "POST",
      body: JSON.stringify({ sim_smoke: simSmoke }),
    }),
  saveMission: (id: string) =>
    apiRequest<{ saved: string[] }>(`/api/missions/${encodeURIComponent(id)}/save`, { method: "POST" }),
  undoMission: (id: string) =>
    apiRequest<{ ok: boolean }>(`/api/missions/${encodeURIComponent(id)}/undo`, {
      method: "POST",
      body: "{}",
    }),
  audit: () => apiRequest<{ entries: AuditEntry[] }>("/api/audit"),
  exportZipUrl: (id: string) => `/api/missions/${encodeURIComponent(id)}/export.zip`,
  exportPffUrl: (id: string) => `/api/missions/${encodeURIComponent(id)}/export.pff`,

  lobbies: () => apiRequest<{ lobbies: LobbyState[] }>("/api/lobbies"),
  createLobby: (body: {
    name: string;
    mode?: string;
    min_players?: number;
    max_players?: number;
    join_password?: string;
    mission: string;
    modifiers?: Record<string, unknown>;
    enhanced_rockets?: boolean;
    enhanced_cannon?: boolean;
    enhanced_hellfires?: boolean;
    allow_enhanced_render_distance?: boolean;
    allow_aircraft_selection?: boolean;
    /** Creation-time gameplay tuning in the `modifiers.tuning` wire shape;
     *  omitted values inherit the server's persisted last-used profile. */
    gameplay_tuning?: Record<string, unknown> | null;
    /** Compatibility creation field. Omit it, or pass `"modern"`; every
     *  other value is rejected because modern server-authoritative state
     *  replication is the sole multiplayer mode. */
    sync_mode?: string;
  }) => apiRequest<{ id: number }>("/api/lobbies", { method: "POST", body: JSON.stringify(body) }),
  /** Partial update of a waiting lobby's settings; the server rejects
   *  edits while an epoch is running, refuses to enable enhanced_rockets
   *  or enhanced_cannon while an incapable player is seated, requires every joined player
   *  to advertise `gameplay_tuning` for a non-stock tuning profile, enforces
   *  mode/mission-type compatibility, and rebuilds the servable bundle for a
   *  `mission` swap (both tuning and mission changes clear all ready flags). */
  updateLobby: (
    id: number,
    body: {
      name?: string;
      mode?: string;
      death_policy?: string;
      enhanced_rockets?: boolean;
      enhanced_cannon?: boolean;
      enhanced_hellfires?: boolean;
      allow_enhanced_render_distance?: boolean;
      allow_aircraft_selection?: boolean;
      gameplay_tuning?: Record<string, unknown> | null;
      mission?: string;
    },
  ) =>
    apiRequest<LobbyState>(`/api/lobbies/${id}`, { method: "PUT", body: JSON.stringify(body) }),
  startLobby: (id: number) => apiRequest(`/api/lobbies/${id}/start`, { method: "POST", body: "{}" }),
  stopLobby: (id: number) => apiRequest(`/api/lobbies/${id}/stop`, { method: "POST", body: "{}" }),
  restartLobby: (id: number) =>
    apiRequest<{ ok: boolean; state: string }>(`/api/lobbies/${id}/restart`, { method: "POST", body: "{}" }),
  kickPlayer: (id: number, slot: number) =>
    apiRequest(`/api/lobbies/${id}/kick/${slot}`, { method: "POST", body: "{}" }),
  deleteLobby: (id: number) => apiRequest(`/api/lobbies/${id}`, { method: "DELETE" }),
  /** Live roster feed for a lobby. World positions are replicated in
   *  modern world state rather than exposed through this endpoint. See
   *  `LobbyPlayers` in types.ts. */
  lobbyPlayers: (id: number) => apiRequest<LobbyPlayers>(`/api/lobbies/${id}/players`),

  settings: () => apiRequest<ServerSettings>("/api/settings"),
  updateSettings: (body: Partial<ServerSettings>) =>
    apiRequest<ServerSettings>("/api/settings", { method: "PUT", body: JSON.stringify(body) }),
};

export function wsUrl(path: string): string {
  const protocol = location.protocol === "https:" ? "wss:" : "ws:";
  return `${protocol}//${location.host}${path}`;
}

export function openLobbyWs(onEvent: (event: Record<string, unknown>) => void): WebSocket {
  const lobbySocket = new WebSocket(wsUrl("/ws/lobbies"));
  lobbySocket.onmessage = (messageEvent) => {
    try {
      onEvent(JSON.parse(messageEvent.data as string));
    } catch {
      /* ignore */
    }
  };
  return lobbySocket;
}

export function openEditorWs(missionId: string, onEvent: (event: Record<string, unknown>) => void): WebSocket {
  const editorSocket = new WebSocket(wsUrl(`/ws/editor/${encodeURIComponent(missionId)}`));
  editorSocket.onmessage = (messageEvent) => {
    try {
      onEvent(JSON.parse(messageEvent.data as string));
    } catch {
      /* ignore */
    }
  };
  return editorSocket;
}
