import React, { useEffect, useState } from 'react';
import { CONFIG } from '../config';
import { BuildVersion, FRONTEND_VERSION, versionLabel } from '../version';

// Polls the backend's version (it changes on every rebuild), so the UI shows
// which frontend build is running and which backend build it talks to.
export const useBackendVersion = (intervalMs = 15000): BuildVersion | null => {
  const [backend, setBackend] = useState<BuildVersion | null>(null);
  useEffect(() => {
    let alive = true;
    const load = async () => {
      try {
        const res = await fetch(`${CONFIG.BACKEND_URL}/api/version`, { credentials: 'include' });
        if (!res.ok) return;
        const data = await res.json();
        if (alive) setBackend({ version: String(data.version ?? ''), buildTime: String(data.buildTime ?? '') });
      } catch {
        /* offline: keep the last known version */
      }
    };
    load();
    const id = setInterval(load, intervalMs);
    return () => {
      alive = false;
      clearInterval(id);
    };
  }, [intervalMs]);
  return backend;
};

const BuildVersions: React.FC<{ backend: BuildVersion | null }> = ({ backend }) => (
  <div className="build-versions" title="frontend and backend build versions">
    <span className="build-version build-version-frontend">frontend {versionLabel(FRONTEND_VERSION)}</span>
    <span className="build-version build-version-backend">backend {versionLabel(backend)}</span>
  </div>
);

export default BuildVersions;
