const PROGRESS_PHASE_ORDER: Record<string, number> = {
  downloading: 0,
  transcoding: 1,
  tagging: 2,
};

export function overallTrackProgress(status: string, percent: number): number {
  if (status === 'completed') return 100;
  const phaseIndex = PROGRESS_PHASE_ORDER[status];
  if (phaseIndex === undefined) return percent;
  const phaseSpan = 100 / 3;
  return Math.min(100, phaseIndex * phaseSpan + (percent / 100) * phaseSpan);
}
