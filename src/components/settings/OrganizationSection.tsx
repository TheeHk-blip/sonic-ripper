import { memo, useState } from 'react';
import { FolderOpen, RefreshCw } from 'lucide-react';
import { useAppSettings } from '../../context/AppSettingsContext';
import ToggleSwitch from '../ui/ToggleSwitch';
import {
  DEFAULT_CONCURRENCY,
  FILE_NAMING_PATTERNS,
  FOLDER_NAMING_PATTERNS,
  MAX_CONCURRENCY,
  MIN_CONCURRENCY,
} from './constants';

function OrganizationSection() {
  const {
    appSettings,
    appSettingsLoading: folderLoading,
    settings,
    settingsRef,
    updateSettings,
    pickFolder,
  } = useAppSettings();

  const downloadFolder = appSettings?.downloadFolder ?? null;
  const savedConcurrency = settings.concurrency ?? DEFAULT_CONCURRENCY;
  const [concurrencyDraft, setConcurrencyDraft] = useState<{
    base: number;
    value: number;
  } | null>(null);
  const displayedConcurrency =
    concurrencyDraft && concurrencyDraft.base === savedConcurrency
      ? concurrencyDraft.value
      : savedConcurrency;

  const [folderPicking, setFolderPicking] = useState(false);

  const commitConcurrency = (nextValue: number) => {
    setConcurrencyDraft(null);
    const current = settingsRef.current;
    if ((current.concurrency ?? DEFAULT_CONCURRENCY) === nextValue) return;
    updateSettings({ ...current, concurrency: nextValue });
  };

  const handleChangeFolder = async () => {
    setFolderPicking(true);
    try {
      await pickFolder();
    } catch (err) {
      console.error('Failed to pick download folder:', err);
    } finally {
      setFolderPicking(false);
    }
  };

  return (
    <>
      <div className="mb-5">
        <span className="block text-xs font-black uppercase tracking-wider text-cream mb-1">
          File Naming Pattern
        </span>
        <span className="block text-xs text-rust leading-relaxed font-mono mb-3">
          Choose how output filenames are structured when saved or zipped.
        </span>
        <div className="grid grid-cols-1 sm:grid-cols-2 md:grid-cols-4 gap-2">
          {FILE_NAMING_PATTERNS.map(pattern => {
            const active = (settings.namingPattern || 'artist_title') === pattern.id;
            return (
              <button
                key={pattern.id}
                type="button"
                onClick={() => updateSettings({ ...settings, namingPattern: pattern.id })}
                className={`p-3 text-left rounded-md transition-all flex flex-col justify-between cursor-pointer ${
                  active ? 'bg-olive' : 'bg-charcoal hover:text-gold'
                }`}
              >
                <span className={`text-xs font-bold tracking-tight ${active ? 'text-gold' : ''}`}>
                  {pattern.label}
                </span>
                <span className="text-[9px] text-cream/60 mt-1 truncate">{pattern.example}</span>
              </button>
            );
          })}
        </div>
      </div>

      <div className="mb-5">
        <span className="block text-xs font-black uppercase tracking-wider text-cream mb-1">
          Folder Naming Pattern
        </span>
        <span className="block text-xs text-rust leading-relaxed font-mono mb-3">
          Choose how the containing folder is named for an album download. Playlists can&apos;t be
          attributed to one album or artist, so this only applies to albums.
        </span>
        <div className="grid grid-cols-1 sm:grid-cols-2 md:grid-cols-3 gap-2">
          {FOLDER_NAMING_PATTERNS.map(pattern => {
            const active = (settings.folderNamingPattern || 'album_artist') === pattern.id;
            return (
              <button
                key={pattern.id}
                type="button"
                onClick={() => updateSettings({ ...settings, folderNamingPattern: pattern.id })}
                className={`p-3 text-left rounded-md transition-all duration-300 flex flex-col justify-between cursor-pointer ${
                  active ? 'bg-olive' : 'bg-charcoal hover:text-gold'
                }`}
              >
                <span className={`text-xs font-bold tracking-tight ${active ? 'text-gold' : ''}`}>
                  {pattern.label}
                </span>
                <span className="text-[9px] text-cream/60 mt-1 truncate">{pattern.example}</span>
              </button>
            );
          })}
        </div>
      </div>

      <div className="space-y-4">
        <div className="flex items-start justify-between gap-4">
          <div className="flex flex-col gap-1">
            <span className="text-xs font-black uppercase tracking-wider text-cream">
              Embed ID3 Tags &amp; Artwork
            </span>
            <span className="text-[10px] md:text-xs text-rust leading-relaxed">
              Embeds Title, Artist, Album, Year, Track Number, and High-Res Artwork directly into
              the audio file headers.
            </span>
          </div>
          <ToggleSwitch
            label="Embed ID3 Tags & Artwork"
            checked={settings.embedId3Tags !== false}
            onChange={() =>
              updateSettings({ ...settings, embedId3Tags: settings.embedId3Tags === false })
            }
          />
        </div>

        <div className="flex items-start justify-between gap-4">
          <div className="flex flex-col gap-1 min-w-0">
            <span className="text-xs font-black uppercase tracking-wider text-cream">
              Download Folder
            </span>
            <span className="text-[10px] md:text-sm text-rust leading-relaxed truncate">
              {folderLoading
                ? 'Loading…'
                : downloadFolder ||
                  'No folder set — downloads will be blocked until you choose one.'}
            </span>
          </div>
          <button
            type="button"
            onClick={handleChangeFolder}
            disabled={folderPicking}
            className="shrink-0 px-3 py-2 bg-gold/40 rounded-sm text-[10px] font-black uppercase tracking-wider transition-all duration-200 flex items-center gap-2 cursor-pointer disabled:opacity-40"
          >
            {folderPicking ? (
              <RefreshCw className="w-3.5 h-3.5 animate-spin" />
            ) : (
              <FolderOpen className="w-3.5 h-3.5" />
            )}
            {downloadFolder ? 'Change' : 'Choose'}
          </button>
        </div>

        <div className="flex items-start justify-between gap-4">
          <div className="flex flex-col gap-1">
            <span className="text-xs font-black uppercase tracking-wider text-cream">
              Skip Missing Tracks
            </span>
            <span className="text-[10px] md:text-sm text-rust leading-relaxed">
              Automatically skip tracks that are unavailable or fail to download instead of aborting
              the batch.
            </span>
          </div>
          <ToggleSwitch
            label="Skip Missing Tracks"
            checked={Boolean(settings.skipMissingTracks)}
            onChange={() =>
              updateSettings({ ...settings, skipMissingTracks: !settings.skipMissingTracks })
            }
          />
        </div>

        <div className="flex flex-col gap-2">
          <div className="flex items-start justify-between gap-4">
            <div className="flex flex-col gap-1 min-w-0">
              <span className="text-xs font-black uppercase tracking-wider text-cream">
                Parallel Downloads
              </span>
              <span className="text-[10px] md:text-sm text-rust leading-relaxed">
                Each track spawns its own download and conversion process, so this mostly trades CPU
                load and connection count for speed — not just bandwidth. Lower it if your machine
                struggles or downloads stall.
              </span>
            </div>
            <span className="shrink-0 text-sm font-mono text-gold tabular-nums">
              {displayedConcurrency}
            </span>
          </div>
          <input
            type="range"
            min={MIN_CONCURRENCY}
            max={MAX_CONCURRENCY}
            step={1}
            value={displayedConcurrency}
            onChange={e =>
              setConcurrencyDraft({ base: savedConcurrency, value: Number(e.target.value) })
            }
            onPointerUp={e => commitConcurrency(Number(e.currentTarget.value))}
            onKeyUp={e => commitConcurrency(Number(e.currentTarget.value))}
            onBlur={e => commitConcurrency(Number(e.currentTarget.value))}
            className="w-full accent-olive cursor-pointer"
          />
          <div className="flex justify-between text-[9px] text-cream/40 uppercase tracking-wider">
            <span>{MIN_CONCURRENCY} · Gentle</span>
            <span>{MAX_CONCURRENCY} · Max</span>
          </div>
        </div>
      </div>
    </>
  );
}

export default memo(OrganizationSection);
