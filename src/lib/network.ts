export const MIN_SPEED_LIMIT_KBPS = 16;
export const MAX_SPEED_LIMIT_KBPS = 1_000_000;

export const SPEED_LIMIT_PRESETS: { label: string; value: number | null }[] = [
  { label: 'Unlimited', value: null },
  { label: '256 KB/s', value: 256 },
  { label: '512 KB/s', value: 512 },
  { label: '1 MB/s', value: 1024 },
  { label: '2 MB/s', value: 2048 },
  { label: '5 MB/s', value: 5120 },
  { label: '10 MB/s', value: 10240 },
];

export function formatNetworkSpeed(bytesPerSec: number): string {
  const KB = 1024;
  const MB = 1024 * 1024;
  const GB = 1024 * 1024 * 1024;
  if (bytesPerSec >= GB) {
    return `${(bytesPerSec / GB).toFixed(2)} GB/s`;
  }
  if (bytesPerSec >= MB) {
    return `${(bytesPerSec / MB).toFixed(2)} MB/s`;
  }
  if (bytesPerSec >= KB) {
    return `${Math.round(bytesPerSec / KB)} KB/s`;
  }
  return `${Math.max(0, Math.round(bytesPerSec))} B/s`;
}

export function formatSpeedLimitKbps(kbps: number | null | undefined): string {
  if (!kbps || kbps <= 0) return 'Unlimited';
  if (kbps >= 1024 && kbps % 1024 === 0) {
    return `${kbps / 1024} MB/s`;
  }
  if (kbps >= 1024) {
    return `${(kbps / 1024).toFixed(1)} MB/s`;
  }
  return `${kbps} KB/s`;
}

export function parseCustomSpeedLimitKbps(
  raw: string
): { ok: true; value: number | null } | { ok: false; error: string } {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { ok: true, value: null };
  }
  const parsed = Number(trimmed);
  if (!Number.isFinite(parsed) || parsed <= 0) {
    return {
      ok: false,
      error: `Enter a value in KB/s (${MIN_SPEED_LIMIT_KBPS}–${MAX_SPEED_LIMIT_KBPS}).`,
    };
  }
  const clamped = Math.min(
    MAX_SPEED_LIMIT_KBPS,
    Math.max(MIN_SPEED_LIMIT_KBPS, Math.round(parsed))
  );
  return { ok: true, value: clamped };
}
