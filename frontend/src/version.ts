// Versions shown in the UI: this frontend's release + build time, and the
// backend's (reported by GET /api/version), so a live update is visible.
import buildInfo from 'virtual:build-info';

export interface BuildVersion {
  version: string;
  buildTime: string;
}

export const FRONTEND_VERSION: BuildVersion = buildInfo;

/** "v0.4.1.20261224T113000" */
export function versionLabel(v: BuildVersion | null | undefined): string {
  if (!v || !v.version) return 'unknown';
  return `v${v.version}.${v.buildTime || 'unknown'}`;
}
