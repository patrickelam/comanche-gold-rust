// Settings & MCP Tokens tab (spec §5 view 4): asset status, MCP
// connection snippet, scoped Bearer token create/revoke, audit feed.

import { useEffect, useState } from "react";
import { api } from "../api";
import type { AuditEntry, SetupStatus, TokenInfo } from "../types";

interface Props {
  status: SetupStatus | null;
  onError: (message: string) => void;
}

const ALL_SCOPES = ["editor:read", "editor:write", "lobby:admin"] as const;

export default function Settings({ status, onError }: Props) {
  const [tokens, setTokens] = useState<TokenInfo[]>([]);
  const [tokenLabel, setTokenLabel] = useState("mcp-agent");
  const [scopes, setScopes] = useState<string[]>(["editor:read"]);
  const [minted, setMinted] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [configCopied, setConfigCopied] = useState(false);
  const [audit, setAudit] = useState<AuditEntry[]>([]);

  const refresh = () => {
    api.tokens().then((tokensResponse) => setTokens(tokensResponse.tokens)).catch((error) => onError(String(error.message ?? error)));
  };

  useEffect(() => {
    refresh();
    // Audit log lives in the tokens response path on the server; when the
    // dedicated endpoint is unavailable the list simply stays empty.
    api.tokens()
      .then(() => fetch("/api/audit").then((response) => (response.ok ? response.json() : { entries: [] })))
      .then((auditResponse: { entries?: AuditEntry[] }) => setAudit(auditResponse.entries ?? []))
      .catch(() => setAudit([]));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const create = async () => {
    try {
      const createdToken = await api.createToken(tokenLabel, scopes);
      setMinted(createdToken.token);
      setCopied(false);
      refresh();
    } catch (error) {
      onError(error instanceof Error ? error.message : "create failed");
    }
  };

  const mcpSnippet = `{
  "mcpServers": {
    "comanche-gold": {
      "url": "${location.origin}/mcp",
      "headers": { "Authorization": "Bearer cg_mcp_..." }
    }
  }
}`;

  return (
    <div className="grid h-full grid-cols-2 gap-3 overflow-y-auto p-3">
      <div className="space-y-3">
        <section className="rounded border border-neutral-800 bg-neutral-900 p-3">
          <h3 className="mb-2 text-sm font-semibold">Assets</h3>
          <div className="text-xs">
            status: {status?.assets_present ? "mounted" : "missing"}
            {status?.asset_dir && <div className="text-neutral-500">dir: {status.asset_dir}</div>}
          </div>
        </section>

        <section className="rounded border border-neutral-800 bg-neutral-900 p-3">
          <div className="mb-2 flex items-center justify-between">
            <h3 className="text-sm font-semibold">MCP Connection</h3>
            <button
              className="rounded border border-neutral-700 px-2 py-0.5 text-xs text-neutral-300 hover:bg-neutral-800"
              title="Copy the MCP client config JSON to the clipboard"
              onClick={() => {
                navigator.clipboard.writeText(mcpSnippet).then(() => {
                  setConfigCopied(true);
                  setTimeout(() => setConfigCopied(false), 1500);
                });
              }}
            >
              {configCopied ? "✓ copied" : "Copy config"}
            </button>
          </div>
          <pre className="overflow-x-auto rounded bg-neutral-950 p-2 text-xs text-neutral-300">{mcpSnippet}</pre>
          <p className="mt-1 text-xs text-neutral-500">
            stdio alternative: <code>cg-server mcp --server-url {location.origin} --token cg_mcp_...</code>
          </p>
        </section>

        <section className="rounded border border-neutral-800 bg-neutral-900 p-3">
          <h3 className="mb-2 text-sm font-semibold">Audit Log</h3>
          {audit.length === 0 ? (
            <p className="text-xs text-neutral-600">no recorded MCP mutations</p>
          ) : (
            <div className="max-h-48 space-y-0.5 overflow-y-auto text-xs">
              {audit.slice(-50).reverse().map((entry, entryIndex) => (
                <div key={entryIndex} className="text-neutral-400">
                  <span className="text-neutral-600">{entry.unix}</span> {entry.actor}:{entry.identity} {entry.action}
                  {entry.subject ? ` ${entry.subject}` : ""} — {entry.detail}
                </div>
              ))}
            </div>
          )}
        </section>
      </div>

      <div className="space-y-3">
        <section className="rounded border border-neutral-800 bg-neutral-900 p-3">
          <h3 className="mb-2 text-sm font-semibold">Create Bearer Token</h3>
          <input
            className="mb-2 w-full rounded border border-neutral-700 bg-neutral-800 px-2 py-1 text-xs"
            value={tokenLabel}
            onChange={(event) => setTokenLabel(event.target.value)}
          />
          <div className="mb-2 flex gap-3 text-xs">
            {ALL_SCOPES.map((scope) => (
              <label key={scope} className="flex items-center gap-1">
                <input
                  type="checkbox"
                  checked={scopes.includes(scope)}
                  onChange={(event) =>
                    setScopes(event.target.checked ? [...scopes, scope] : scopes.filter((candidateScope) => candidateScope !== scope))
                  }
                />
                {scope}
              </label>
            ))}
          </div>
          <button onClick={() => void create()} className="rounded bg-emerald-600 px-3 py-1 text-xs font-semibold">
            Mint Token
          </button>
          {minted && (
            <div className="mt-2 rounded border border-amber-600 bg-amber-950/40 p-2 text-xs">
              <div className="flex items-center justify-between">
                <span className="font-semibold text-amber-300">Shown once — copy now:</span>
                <button
                  className="rounded border border-amber-700 px-2 py-0.5 text-amber-200 hover:bg-amber-900"
                  onClick={() => {
                    navigator.clipboard.writeText(minted).then(() => {
                      setCopied(true);
                      setTimeout(() => setCopied(false), 2000);
                    });
                  }}
                >
                  {copied ? "✓ copied" : "copy"}
                </button>
              </div>
              <code className="break-all text-amber-100">{minted}</code>
            </div>
          )}
        </section>

        <section className="rounded border border-neutral-800 bg-neutral-900 p-3">
          <h3 className="mb-2 text-sm font-semibold">Tokens</h3>
          {tokens.length === 0 && <p className="text-xs text-neutral-600">none yet</p>}
          {tokens.map((tokenInfo) => (
            <div key={tokenInfo.id} className="mb-1 flex items-center justify-between rounded border border-neutral-800 px-2 py-1 text-xs">
              <div>
                <span className="font-semibold">{tokenInfo.label}</span>
                <span className="ml-2 text-neutral-500">#{tokenInfo.id} [{tokenInfo.scopes.join(", ")}]</span>
              </div>
              <button
                onClick={() => void api.revokeToken(tokenInfo.id).then(refresh)}
                className="text-red-400 hover:underline"
              >
                revoke
              </button>
            </div>
          ))}
        </section>
      </div>
    </div>
  );
}
