import { useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import {
  FolderOpen,
  Wrench,
  RefreshCw,
  Eye,
  Play,
  AlertTriangle,
  CheckCircle2,
} from 'lucide-react';
import { FixTagsResult } from '../types';
import { fixArtistFolder, pickFolder } from '../lib/api';
import { friendlyError } from '../lib/errors';
import ProgressBar from './ui/ProgressBar';

interface TagFixerViewProps {
  initialFolder?: string;
  initialArtist?: string;
}

interface TagFixProgressPayload {
  phase: string;
  completed: number;
  total: number;
  message: string;
}

export default function TagFixerView({ initialFolder, initialArtist }: TagFixerViewProps) {
  const [folder, setFolder] = useState(initialFolder ?? '');
  const [artistName, setArtistName] = useState(initialArtist ?? '');
  const [refreshIndex, setRefreshIndex] = useState(true);
  const [offline, setOffline] = useState(false);
  const [strict, setStrict] = useState(false);
  const [forceYtm, setForceYtm] = useState(false);

  const [isRunning, setIsRunning] = useState(false);
  const [progress, setProgress] = useState<TagFixProgressPayload | null>(null);
  const [result, setResult] = useState<FixTagsResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [prevTarget, setPrevTarget] = useState({ initialFolder, initialArtist });

  if (
    !isRunning &&
    (prevTarget.initialFolder !== initialFolder || prevTarget.initialArtist !== initialArtist)
  ) {
    setPrevTarget({ initialFolder, initialArtist });
    if (initialFolder !== undefined) setFolder(initialFolder);
    if (initialArtist !== undefined) setArtistName(initialArtist);
  }

  useEffect(() => {
    let active = true;
    const unlistenPromise = listen<TagFixProgressPayload>('tag-fix-progress', event => {
      if (active) setProgress(event.payload);
    }).catch(() => undefined);

    return () => {
      active = false;
      unlistenPromise.then(unlisten => unlisten?.());
    };
  }, []);

  const handleBrowseFolder = async () => {
    const picked = await pickFolder();
    if (picked) {
      setFolder(picked);
      setError(null);
    }
  };

  const runFixer = async (dryRun: boolean) => {
    if (!folder.trim()) {
      setError('Choose or enter an artist folder first.');
      return;
    }
    setIsRunning(true);
    setError(null);
    setProgress(null);

    try {
      const res = await fixArtistFolder({
        folder: folder.trim(),
        artistName: artistName.trim() || undefined,
        dryRun,
        offline,
        refreshIndex,
        strict,
        forceYtm,
      });
      setResult(res);
    } catch (err) {
      console.error('[TagFixerView] failed to fix artist folder:', err);
      setError(friendlyError(err, { preserveUnknown: true }));
    } finally {
      setIsRunning(false);
    }
  };

  const progressPercent =
    progress && progress.total > 0
      ? Math.min(100, Math.round((progress.completed / progress.total) * 100))
      : 0;

  return (
    <div className="h-full overflow-y-auto p-4 md:p-5 space-y-4">
      <div>
        <span className="uppercase font-display text-rust font-bold flex items-center gap-2">
          <Wrench className="size-4" />
          Fix Artist Folder Tags
        </span>
        <p className="text-xs text-cream/70 mt-0.5">
          Removes producers, writers, legal aliases, and channel handles from existing audio tags
          while preserving primary + featured artists and Opus artwork.
        </p>
      </div>

      <div className="space-y-3">
        <div className="grid grid-cols-1 md:grid-cols-12 gap-3">
          <div className="md:col-span-8 flex items-center gap-2">
            <button
              type="button"
              onClick={handleBrowseFolder}
              disabled={isRunning}
              className="px-3 py-2 bg-rust hover:bg-gold hover:text-charcoal rounded-sm text-xs font-medium flex items-center gap-1.5 cursor-pointer shrink-0 transition-colors"
            >
              <FolderOpen className="size-4" />
              <span>Pick Folder</span>
            </button>
            <input
              type="text"
              value={folder}
              onChange={e => {
                setFolder(e.target.value);
                setError(null);
              }}
              placeholder="/path/to/Music/Artist"
              className="flex-1 py-2 px-3 bg-charcoal/60 border border-olive/60 rounded-sm outline-none text-xs"
              disabled={isRunning}
            />
          </div>

          <div className="md:col-span-4">
            <input
              type="text"
              value={artistName}
              onChange={e => setArtistName(e.target.value)}
              placeholder="Artist name override (default: folder name)"
              className="w-full py-2 px-3 bg-charcoal/60 border border-olive/60 rounded-sm outline-none text-xs"
              disabled={isRunning}
            />
          </div>
        </div>

        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex flex-wrap items-center gap-4 text-xs">
            <label className="flex items-center gap-1.5 cursor-pointer select-none">
              <input
                type="checkbox"
                checked={refreshIndex}
                onChange={e => setRefreshIndex(e.target.checked)}
                disabled={isRunning || offline}
                className="accent-gold"
              />
              <span>Refresh YTM Index</span>
            </label>
            <label className="flex items-center gap-1.5 cursor-pointer select-none">
              <input
                type="checkbox"
                checked={offline}
                onChange={e => setOffline(e.target.checked)}
                disabled={isRunning}
                className="accent-gold"
              />
              <span>Offline Only</span>
            </label>
            <label className="flex items-center gap-1.5 cursor-pointer select-none">
              <input
                type="checkbox"
                checked={strict}
                onChange={e => setStrict(e.target.checked)}
                disabled={isRunning}
                className="accent-gold"
              />
              <span>Strict Mode</span>
            </label>
            <label className="flex items-center gap-1.5 cursor-pointer select-none">
              <input
                type="checkbox"
                checked={forceYtm}
                onChange={e => setForceYtm(e.target.checked)}
                disabled={isRunning || offline}
                className="accent-gold"
              />
              <span>Bypass Cost Guard</span>
            </label>
          </div>

          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={() => runFixer(true)}
              disabled={isRunning || !folder.trim()}
              className="px-3 py-2 text-xs rounded-sm border border-gold text-gold hover:bg-gold hover:text-charcoal font-medium flex items-center gap-1.5 cursor-pointer disabled:opacity-40 transition-colors"
            >
              {isRunning ? (
                <RefreshCw className="size-3.5 animate-spin" />
              ) : (
                <Eye className="size-3.5" />
              )}
              <span>Dry Run Preview</span>
            </button>
            <button
              type="button"
              onClick={() => runFixer(false)}
              disabled={isRunning || !folder.trim()}
              className="px-3 py-2 text-xs rounded-sm bg-rust hover:bg-gold hover:text-charcoal font-semibold flex items-center gap-1.5 cursor-pointer disabled:opacity-40 transition-colors"
            >
              {isRunning ? (
                <RefreshCw className="size-3.5 animate-spin" />
              ) : (
                <Play className="size-3.5" />
              )}
              <span>
                {result?.dryRun && result.jobs.length > 0
                  ? `Apply ${result.jobs.length} Fix(es)`
                  : 'Fix Tags'}
              </span>
            </button>
          </div>
        </div>
      </div>

      {error && (
        <div className="p-3 rounded-sm bg-rust/20 border border-rust text-xs flex items-start gap-2">
          <AlertTriangle className="size-4 text-rust shrink-0 mt-0.5" />
          <span>{error}</span>
        </div>
      )}

      {isRunning && progress && (
        <div className="p-3 rounded-sm bg-olive/25 border border-olive/60 space-y-1.5">
          <div className="flex items-center justify-between text-xs">
            <span className="text-gold flex items-center gap-2">
              <RefreshCw className="size-3.5 animate-spin" />
              {progress.message}
            </span>
            {progress.total > 0 && <span>{progressPercent}%</span>}
          </div>
          {progress.total > 0 && (
            <ProgressBar
              value={progressPercent}
              heightClassName="h-1.5"
              trackClassName="bg-charcoal rounded-sm"
              fillClassName="bg-gold"
              transitionClassName="transition-transform duration-200"
            />
          )}
        </div>
      )}

      {result && (
        <div className="space-y-3">
          <div className="p-3 rounded-sm bg-brown/40 border border-olive/60 flex flex-wrap items-center justify-between gap-2 text-xs">
            <div className="flex items-center gap-2">
              <CheckCircle2 className="size-4 text-gold shrink-0" />
              <span>
                <strong>{result.artistName}</strong> · Scanned {result.scanned} file(s) ·{' '}
                {result.dryRun
                  ? `${result.jobs.length} change(s) planned`
                  : `Updated ${result.updated}`}{' '}
                · Unchanged {result.unchanged} · Failed {result.failed}
              </span>
            </div>
            {!result.dryRun && result.savedSecs > 0 && (
              <span className="text-[11px] text-gold">
                Done in {result.elapsedSecs.toFixed(1)}s (saved ~{Math.round(result.savedSecs)}s vs
                re-downloading)
              </span>
            )}
          </div>

          {result.avoided && result.avoidedReason && (
            <div className="p-3 rounded-sm bg-rust/20 border border-rust text-xs flex items-center gap-2">
              <AlertTriangle className="size-4 text-rust shrink-0" />
              <span>Cost guard skipped retag: {result.avoidedReason}</span>
            </div>
          )}

          {result.errors.length > 0 && (
            <div className="p-3 rounded-sm bg-rust/15 border border-rust/50 text-[11px] space-y-1">
              {result.errors.map((errLine, idx) => (
                <div key={idx} className="truncate">
                  {errLine}
                </div>
              ))}
            </div>
          )}

          <div className="border border-olive/50 rounded-sm bg-charcoal/50 max-h-96 overflow-y-auto divide-y divide-olive/20">
            {result.jobs.map(job => (
              <div key={job.filePath} className="px-3 py-2 text-xs space-y-1">
                <div className="flex items-center justify-between gap-2">
                  <span className="font-medium text-cream truncate">{job.relativePath}</span>
                  <span className="text-[10px] px-1.5 py-0.5 rounded bg-olive/30 text-gold shrink-0">
                    {job.source}
                  </span>
                </div>
                <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
                  <span className="text-cream/60 line-through">
                    {job.currentArtist || '(empty)'}
                  </span>
                  <span className="text-gold">→</span>
                  <span className="text-gold font-medium">{job.newArtist}</span>
                </div>
              </div>
            ))}
            {result.jobs.length === 0 && (
              <p className="p-4 text-xs text-cream/60 text-center">
                No tag changes needed — all scanned files already match primary + featured artist
                rules.
              </p>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
