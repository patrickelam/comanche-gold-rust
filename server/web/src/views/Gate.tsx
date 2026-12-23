// First-run setup + login gate (spec §5 view 1): admin password wizard,
// Cgold.pff/Resource.pff status + drag-and-drop upload, then login.
// Every action shows progress + success feedback — uploads are large
// (59/152 MB) and used to look dead mid-transfer.

import { useRef, useState } from "react";
import { api } from "../api";
import type { SetupStatus } from "../types";

interface Props {
  status: SetupStatus;
  onDone: () => void;
}

type UploadState =
  | { phase: "idle" }
  | { phase: "uploading"; file: string; percent: number }
  | { phase: "done"; file: string };

function uploadWithProgress(assetKind: "cgold" | "resource", file: File, onPercent: (percent: number) => void) {
  return new Promise<void>((resolve, reject) => {
    const uploadRequest = new XMLHttpRequest();
    uploadRequest.open("POST", `/api/setup/assets/${assetKind}`);
    uploadRequest.setRequestHeader("Content-Type", "application/octet-stream");
    uploadRequest.upload.onprogress = (progressEvent) => {
      if (progressEvent.lengthComputable) onPercent(Math.round((progressEvent.loaded / progressEvent.total) * 100));
      else onPercent(-1);
    };
    uploadRequest.onload = () => {
      if (uploadRequest.status >= 200 && uploadRequest.status < 300) resolve();
      else {
        let errorMessage = `HTTP ${uploadRequest.status}`;
        try {
          errorMessage = JSON.parse(uploadRequest.responseText).error ?? errorMessage;
        } catch {
          /* non-JSON */
        }
        reject(new Error(errorMessage));
      }
    };
    uploadRequest.onerror = () => reject(new Error("network error — connection dropped"));
    uploadRequest.send(file);
  });
}

export default function Gate({ status, onDone }: Props) {
  const [password, setPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [uploaded, setUploaded] = useState<SetupStatus>(status);
  const [uploads, setUploads] = useState<Record<"cgold" | "resource", UploadState>>({
    cgold: { phase: "idle" },
    resource: { phase: "idle" },
  });
  const dragCounter = useRef<Record<string, number>>({});

  const needsPassword = uploaded.needs_password;
  const needsAssets = !uploaded.assets_present;

  const doUpload = async (assetKind: "cgold" | "resource", file: File) => {
    setError(null);
    setNotice(null);
    setUploads((uploadStates) => ({ ...uploadStates, [assetKind]: { phase: "uploading", file: file.name, percent: 0 } }));
    try {
      await uploadWithProgress(assetKind, file, (percent) =>
        setUploads((uploadStates) => ({ ...uploadStates, [assetKind]: { phase: "uploading", file: file.name, percent: percent } })),
      );
      setUploads((uploadStates) => ({ ...uploadStates, [assetKind]: { phase: "done", file: file.name } }));
      const setupStatus = await api.setupStatus();
      setUploaded(setupStatus);
      setNotice(
        setupStatus.assets_present
          ? `${file.name} uploaded — all assets present`
          : `${file.name} uploaded — upload the other archive to finish`,
      );
    } catch (error) {
      setUploads((uploadStates) => ({ ...uploadStates, [assetKind]: { phase: "idle" } }));
      setError(error instanceof Error ? error.message : "upload failed");
    }
  };

  const submitPassword = async () => {
    setError(null);
    setNotice(null);
    if (password.length < 8) return setError("Password must be at least 8 characters");
    if (password !== confirmPassword) return setError("Passwords do not match");
    setBusy(true);
    try {
      await api.setup(password);
      setNotice("Admin password saved — signing you in…");
      onDone();
    } catch (error) {
      setError(error instanceof Error ? error.message : "setup failed");
    } finally {
      setBusy(false);
    }
  };

  const submitLogin = async () => {
    setError(null);
    setNotice(null);
    if (!password) return setError("Enter the admin password");
    setBusy(true);
    try {
      await api.login(password);
      onDone();
    } catch (error) {
      setError(error instanceof Error ? error.message : "login failed");
    } finally {
      setBusy(false);
    }
  };

  const Drop = ({ assetKind, label }: { assetKind: "cgold" | "resource"; label: string }) => {
    const uploadState = uploads[assetKind];
    const uploading = uploadState.phase === "uploading";
    return (
      <label
        className={`flex cursor-pointer flex-col items-center justify-center gap-1 rounded border-2 border-dashed p-4 text-xs transition-colors ${
          uploading
            ? "border-sky-500 bg-sky-950/30"
            : uploadState.phase === "done"
              ? "border-emerald-600 bg-emerald-950/30"
              : "border-neutral-600 hover:border-emerald-500"
        }`}
        onDragOver={(event) => event.preventDefault()}
        onDragEnter={(event) => {
          event.preventDefault();
          dragCounter.current[assetKind] = (dragCounter.current[assetKind] ?? 0) + 1;
        }}
        onDragLeave={() => {
          dragCounter.current[assetKind] = Math.max(0, (dragCounter.current[assetKind] ?? 0) - 1);
        }}
        onDrop={(event) => {
          event.preventDefault();
          dragCounter.current[assetKind] = 0;
          const droppedFile = event.dataTransfer.files?.[0];
          if (droppedFile && !uploading) void doUpload(assetKind, droppedFile);
        }}
      >
        <span className="font-semibold">{label}</span>
        {uploading ? (
          <>
            <span className="text-sky-300">
              uploading {uploadState.file}
              {uploadState.percent >= 0 ? ` — ${uploadState.percent}%` : "…"}
            </span>
            <div className="h-1 w-full overflow-hidden rounded bg-neutral-800">
              <div
                className="h-full bg-sky-500 transition-all"
                style={{ width: uploadState.percent >= 0 ? `${uploadState.percent}%` : "100%" }}
              />
            </div>
          </>
        ) : uploadState.phase === "done" ? (
          <span className="text-emerald-400">✓ {uploadState.file} uploaded</span>
        ) : (
          <span className="text-neutral-500">drop file or click to browse</span>
        )}
        <input
          type="file"
          className="hidden"
          disabled={uploading}
          onChange={(event) => {
            const selectedFile = event.target.files?.[0];
            event.target.value = "";
            if (selectedFile) void doUpload(assetKind, selectedFile);
          }}
        />
      </label>
    );
  };

  return (
    <div className="mx-auto mt-24 w-full max-w-md rounded border border-neutral-800 bg-neutral-900 p-6">
      <h1 className="mb-4 text-lg font-bold text-emerald-400">Comanche Gold Server</h1>

      {needsAssets && (
        <div className="mb-4">
          <p className="mb-2 text-sm text-neutral-300">
            Retail archives not found. Mount <code>/assets</code> or upload
            <code> Cgold.pff</code> and <code>Resource.pff</code> from your game install:
          </p>
          <div className="grid grid-cols-2 gap-2">
            <Drop assetKind="cgold" label="Cgold.pff" />
            <Drop assetKind="resource" label="Resource.pff" />
          </div>
        </div>
      )}

      {needsPassword ? (
        <div className="space-y-3">
          <p className="text-sm text-neutral-300">First run: set the admin password.</p>
          <input
            type="password"
            placeholder="Admin password (≥ 8 chars)"
            className="w-full rounded border border-neutral-700 bg-neutral-800 px-3 py-2 text-sm"
            value={password}
            onChange={(event) => setPassword(event.target.value)}
          />
          <input
            type="password"
            placeholder="Confirm password"
            className="w-full rounded border border-neutral-700 bg-neutral-800 px-3 py-2 text-sm"
            value={confirmPassword}
            onChange={(event) => setConfirmPassword(event.target.value)}
            onKeyDown={(event) => event.key === "Enter" && void submitPassword()}
          />
          <button
            disabled={busy}
            onClick={() => void submitPassword()}
            className="w-full rounded bg-emerald-600 py-2 text-sm font-semibold hover:bg-emerald-500 disabled:opacity-50"
          >
            {busy ? "Saving…" : "Complete Setup"}
          </button>
        </div>
      ) : (
        <div className="space-y-3">
          <input
            type="password"
            placeholder="Admin password"
            className="w-full rounded border border-neutral-700 bg-neutral-800 px-3 py-2 text-sm"
            value={password}
            onChange={(event) => setPassword(event.target.value)}
            onKeyDown={(event) => event.key === "Enter" && void submitLogin()}
            autoFocus
          />
          <button
            disabled={busy}
            onClick={() => void submitLogin()}
            className="w-full rounded bg-emerald-600 py-2 text-sm font-semibold hover:bg-emerald-500 disabled:opacity-50"
          >
            {busy ? "Signing in…" : "Log In"}
          </button>
        </div>
      )}

      {notice && <p className="mt-3 text-sm text-emerald-400">{notice}</p>}
      {error && <p className="mt-3 text-sm text-red-400">{error}</p>}
      <p className="mt-4 text-xs text-neutral-500">
        assets: {uploaded.assets_present ? "mounted" : "missing"}
        {uploaded.asset_dir ? ` @ ${uploaded.asset_dir}` : ""}
      </p>
    </div>
  );
}
