import React, { useEffect, useMemo, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import {
  Search,
  RefreshCw,
  FolderOpen,
  Download,
  Wrench,
  CheckSquare,
  Square,
  AlertTriangle,
  Sliders,
  X,
  Disc3,
  Music,
} from 'lucide-react';
import {
  CatalogDiscoverResult,
  CatalogDownloadResult,
  CatalogItem,
  DownloadSettings,
} from '../types';
import {
  cancelArtistCatalog,
  discoverArtistCatalog,
  downloadArtistCatalog,
  pickFolder,
} from '../lib/api';
import SettingsPanel from './SettingsPanel';

interface CatalogViewProps {
  settings: DownloadSettings;
  onSettingsChange: (next: DownloadSettings) => void;
  onOpenTagFixer: (folder: string, artistName?: string) => void;
}

interface CatalogProgressPayload {
  phase: string;
  completed: number;
  total: number;
  currentKey?: string | null;
  currentTitle: string;
  itemKind?: string | null;
  itemStatus?: string | null;
  message: string;
}

function statusBadgeClass(status: string): string {
  switch (status) {
    case 'downloaded':
    case 'on_disk':
      return 'bg-olive/50 text-gold border border-olive';
    case 'album_track':
      return 'bg-charcoal text-cream/70 border border-olive/40';
    case 'failed':
    case 'unresolved':
      return 'bg-rust/30 text-cream border border-rust';
    case 'downloading':
      return 'bg-gold/25 text-gold border border-gold';
    default:
      return 'bg-charcoal/80 text-cream/80 border border-cream/20';
  }
}

function formatStatusLabel(status: string): string {
  switch (status) {
    case 'on_disk':
      return 'On Disk';
    case 'downloaded':
      return 'Downloaded';
    case 'album_track':
      return 'In Album';
    case 'failed':
      return 'Failed';
    case 'unresolved':
      return 'Unresolved';
    case 'downloading':
      return 'Downloading';
    case 'cancelled':
      return 'Cancelled';
    default:
      return 'Pending';
  }
}

export default function CatalogView({
  settings,
  onSettingsChange,
  onOpenTagFixer,
}: CatalogViewProps) {
  const [artist, setArtist] = useState('');
  const [ytmChannel, setYtmChannel] = useState('');
  const [artistFolder, setArtistFolder] = useState('');
  const [refreshIndex, setRefreshIndex] = useState(false);
  const [showDubsReissues, setShowDubsReissues] = useState(false);
  const [showSettingsDrawer, setShowSettingsDrawer] = useState(false);
  const [filterText, setFilterText] = useState('');

  const [isDiscovering, setIsDiscovering] = useState(false);
  const [isDownloading, setIsDownloading] = useState(false);
  const [isCancelling, setIsCancelling] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [progress, setProgress] = useState<CatalogProgressPayload | null>(null);

  const [catalog, setCatalog] = useState<CatalogDiscoverResult | null>(null);
  const [selectedAlbums, setSelectedAlbums] = useState<Set<string>>(new Set());
  const [selectedSingles, setSelectedSingles] = useState<Set<string>>(new Set());
  const [lastResult, setLastResult] = useState<CatalogDownloadResult | null>(null);

  useEffect(() => {
    const unlistenPromise = listen<CatalogProgressPayload>('catalog-progress', event => {
      setProgress(event.payload);
    }).catch(() => undefined);

    return () => {
      unlistenPromise.then(unlisten => unlisten?.());
    };
  }, []);

  const handlePickFolder = async () => {
    const picked = await pickFolder();
    if (picked) {
      setArtistFolder(picked);
      if (catalog) {
        setCatalog({ ...catalog, artistFolder: picked });
      }
    }
  };

  const handleDiscover = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!artist.trim()) {
      setError('Enter an artist name first.');
      return;
    }
    setIsDiscovering(true);
    setError(null);
    setLastResult(null);
    setProgress(null);

    try {
      const res = await discoverArtistCatalog({
        artist: artist.trim(),
        ytmChannel: ytmChannel.trim() || undefined,
        artistFolder: artistFolder.trim() || undefined,
        refreshIndex,
      });
      setCatalog(res);
      setArtistFolder(res.artistFolder);
      setSelectedAlbums(new Set(res.albums.filter(a => a.recommended).map(a => a.key)));
      setSelectedSingles(new Set(res.singles.filter(s => s.recommended).map(s => s.key)));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setIsDiscovering(false);
    }
  };

  const visibleAlbums = useMemo(() => {
    if (!catalog) return [];
    const q = filterText.trim().toLowerCase();
    return catalog.albums.filter(item => {
      if (!showDubsReissues && item.isDubOrReissue && !selectedAlbums.has(item.key)) {
        return false;
      }
      if (q && !item.title.toLowerCase().includes(q) && !item.year.includes(q)) {
        return false;
      }
      return true;
    });
  }, [catalog, showDubsReissues, filterText, selectedAlbums]);

  const visibleSingles = useMemo(() => {
    if (!catalog) return [];
    const q = filterText.trim().toLowerCase();
    return catalog.singles.filter(item => {
      if (!showDubsReissues && item.isDubOrReissue && !selectedSingles.has(item.key)) {
        return false;
      }
      if (q && !item.title.toLowerCase().includes(q) && !item.year.includes(q)) {
        return false;
      }
      return true;
    });
  }, [catalog, showDubsReissues, filterText, selectedSingles]);

  const toggleItem = (kind: 'album' | 'single', key: string) => {
    if (kind === 'album') {
      setSelectedAlbums(prev => {
        const next = new Set(prev);
        if (next.has(key)) next.delete(key);
        else next.add(key);
        return next;
      });
    } else {
      setSelectedSingles(prev => {
        const next = new Set(prev);
        if (next.has(key)) next.delete(key);
        else next.add(key);
        return next;
      });
    }
  };

  const selectRecommended = () => {
    if (!catalog) return;
    setSelectedAlbums(new Set(catalog.albums.filter(a => a.recommended).map(a => a.key)));
    setSelectedSingles(new Set(catalog.singles.filter(s => s.recommended).map(s => s.key)));
  };

  const selectMissing = () => {
    if (!catalog) return;
    const missing = (item: CatalogItem) =>
      ['pending', 'failed', 'unresolved', 'cancelled'].includes(item.status);
    setSelectedAlbums(new Set(catalog.albums.filter(missing).map(a => a.key)));
    setSelectedSingles(new Set(catalog.singles.filter(missing).map(s => s.key)));
  };

  const clearSelection = () => {
    setSelectedAlbums(new Set());
    setSelectedSingles(new Set());
  };

  const totalSelected = selectedAlbums.size + selectedSingles.size;

  const handleDownloadSelected = async () => {
    if (!catalog || totalSelected === 0) return;
    setIsDownloading(true);
    setIsCancelling(false);
    setError(null);
    setLastResult(null);

    try {
      const result = await downloadArtistCatalog({
        artist: catalog.artist,
        displayArtist: catalog.displayArtist,
        artistFolder: artistFolder.trim() || catalog.artistFolder,
        selectedAlbumKeys: Array.from(selectedAlbums),
        selectedSingleKeys: Array.from(selectedSingles),
        format: settings.format,
        bitrate: settings.bitrate,
        sampleRate: settings.sampleRate,
        videoQuality: settings.videoQuality,
        embedId3Tags: settings.embedId3Tags !== false,
        concurrency: settings.concurrency,
        autoFixYear: true,
      });
      setLastResult(result);

      // Refresh discovery state cleanly after download finishes so status pills reflect disk
      const refreshed = await discoverArtistCatalog({
        artist: catalog.artist,
        ytmChannel: ytmChannel.trim() || undefined,
        artistFolder: artistFolder.trim() || catalog.artistFolder,
        refreshIndex: false,
      });
      setCatalog(refreshed);
      setSelectedAlbums(new Set(refreshed.albums.filter(a => a.recommended).map(a => a.key)));
      setSelectedSingles(new Set(refreshed.singles.filter(s => s.recommended).map(s => s.key)));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setIsDownloading(false);
      setIsCancelling(false);
    }
  };

  const handleCancel = async () => {
    setIsCancelling(true);
    try {
      await cancelArtistCatalog();
    } catch {
      setIsCancelling(false);
    }
  };

  const progressPercent =
    progress && progress.total > 0
      ? Math.min(100, Math.round((progress.completed / progress.total) * 100))
      : 0;

  return (
    <div className="h-full overflow-y-auto p-4 md:p-5 space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <span className="uppercase font-display text-rust font-bold block">Artist Catalog</span>
          <p className="text-xs text-cream/70 mt-0.5">
            Discover YouTube Music releases & Wikipedia discographies, skip duplicates, and save
            organized into artist folders.
          </p>
        </div>

        <button
          type="button"
          onClick={() => setShowSettingsDrawer(prev => !prev)}
          className={`px-3 py-1.5 text-xs rounded-sm border-2 flex items-center gap-2 cursor-pointer transition-colors ${
            showSettingsDrawer
              ? 'bg-olive text-gold border-gold'
              : 'bg-charcoal border-olive text-cream hover:border-gold'
          }`}
        >
          <Sliders className="size-3.5" />
          <span>
            {settings.format.toUpperCase()} /{' '}
            {settings.format === 'flac' || settings.format === 'wav'
              ? 'Lossless'
              : settings.bitrate}
          </span>
        </button>
      </div>

      {showSettingsDrawer && (
        <div className="border border-olive rounded-sm bg-brown/40 max-h-80 overflow-y-auto">
          <div className="flex justify-between items-center px-4 pt-3">
            <span className="text-xs uppercase tracking-widest text-gold">
              Format, Folder & YouTube Cookies
            </span>
            <button
              type="button"
              onClick={() => setShowSettingsDrawer(false)}
              className="text-cream/70 hover:text-cream cursor-pointer"
            >
              <X className="size-4" />
            </button>
          </div>
          <SettingsPanel settings={settings} onChange={onSettingsChange} />
        </div>
      )}

      <form onSubmit={handleDiscover} className="space-y-3">
        <div className="grid grid-cols-1 md:grid-cols-12 gap-3">
          <div className="md:col-span-6 flex items-center border-2 border-rust rounded-sm bg-charcoal/50">
            <div className="bg-rust p-2">
              <Search className="size-5" />
            </div>
            <input
              type="text"
              value={artist}
              onChange={e => {
                setArtist(e.target.value);
                setError(null);
              }}
              placeholder="Artist name ..."
              className="flex-1 py-2 px-3 bg-transparent outline-none text-sm"
              disabled={isDiscovering || isDownloading}
            />
          </div>

          <div className="md:col-span-4 flex items-center border border-olive/70 rounded-sm bg-charcoal/50">
            <input
              type="text"
              value={ytmChannel}
              onChange={e => setYtmChannel(e.target.value)}
              placeholder="Optional YTM @handle or UC... channel"
              className="flex-1 py-2 px-3 bg-transparent outline-none text-xs"
              disabled={isDiscovering || isDownloading}
            />
          </div>

          <button
            type="submit"
            disabled={isDiscovering || isDownloading || !artist.trim()}
            className="md:col-span-2 px-4 py-2 bg-olive/70 hover:bg-olive text-cream rounded-sm text-sm font-medium flex items-center justify-center gap-2 cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed"
          >
            {isDiscovering ? <RefreshCw className="size-4 animate-spin" /> : 'Discover'}
          </button>
        </div>

        <div className="flex flex-wrap items-center justify-between gap-3 text-xs">
          <div className="flex items-center gap-2 flex-1 min-w-60">
            <button
              type="button"
              onClick={handlePickFolder}
              disabled={isDiscovering || isDownloading}
              className="px-2.5 py-1.5 bg-charcoal border border-olive/60 hover:border-gold rounded-sm flex items-center gap-1.5 cursor-pointer shrink-0"
            >
              <FolderOpen className="size-3.5 text-gold" />
              <span>Target Folder</span>
            </button>
            <input
              type="text"
              value={artistFolder}
              onChange={e => setArtistFolder(e.target.value)}
              placeholder="Auto-resolved inside Settings Download Folder"
              className="flex-1 px-2.5 py-1.5 bg-charcoal/60 border border-olive/40 rounded-sm outline-none text-xs text-cream/90"
              disabled={isDiscovering || isDownloading}
            />
          </div>

          <label className="flex items-center gap-2 cursor-pointer select-none">
            <input
              type="checkbox"
              checked={refreshIndex}
              onChange={e => setRefreshIndex(e.target.checked)}
              disabled={isDiscovering || isDownloading}
              className="accent-gold"
            />
            <span>Force Refresh YTM Index</span>
          </label>
        </div>
      </form>

      {error && (
        <div className="p-3 rounded-sm bg-rust/20 border border-rust text-xs flex items-start gap-2">
          <AlertTriangle className="size-4 text-rust shrink-0 mt-0.5" />
          <span>{error}</span>
        </div>
      )}

      {(isDiscovering || isDownloading) && progress && (
        <div className="p-3 rounded-sm bg-olive/25 border border-olive/60 space-y-1.5">
          <div className="flex items-center justify-between text-xs">
            <span className="font-medium text-gold flex items-center gap-2">
              <RefreshCw className="size-3.5 animate-spin" />
              {progress.message}
            </span>
            <div className="flex items-center gap-2">
              {progress.total > 0 && <span>{progressPercent}%</span>}
              {isDownloading && (
                <button
                  type="button"
                  onClick={handleCancel}
                  disabled={isCancelling}
                  className="px-2 py-0.5 rounded-sm bg-charcoal hover:bg-rust text-[11px] cursor-pointer disabled:opacity-40"
                >
                  {isCancelling ? 'Cancelling…' : 'Cancel'}
                </button>
              )}
            </div>
          </div>
          {progress.total > 0 && (
            <div className="w-full h-1.5 bg-charcoal rounded-sm overflow-hidden">
              <div
                className="h-full bg-gold transition-all duration-200"
                style={{ width: `${progressPercent}%` }}
              />
            </div>
          )}
        </div>
      )}

      {lastResult && (
        <div className="p-3 rounded-sm bg-olive/30 border border-gold/60 text-xs flex flex-wrap items-center justify-between gap-2">
          <span>
            {lastResult.cancelled ? 'Cancelled: ' : 'Finished: '}
            Albums downloaded {lastResult.albumsDownloaded}, on disk {lastResult.albumsSkipped},
            failed {lastResult.albumsFailed} · Singles downloaded {lastResult.singlesDownloaded},
            skipped {lastResult.singlesSkipped}, failed {lastResult.singlesFailed}
          </span>
          <button
            type="button"
            onClick={() => onOpenTagFixer(lastResult.artistFolder, catalog?.displayArtist)}
            className="px-2.5 py-1 bg-charcoal border border-gold/70 hover:bg-gold hover:text-charcoal rounded-sm flex items-center gap-1.5 cursor-pointer transition-colors"
          >
            <Wrench className="size-3.5" />
            <span>Fix Tags on This Folder</span>
          </button>
        </div>
      )}

      {catalog && (
        <div className="space-y-3">
          <div className="p-3 rounded-sm bg-brown/40 border border-olive/50 space-y-2">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <h3 className="font-display text-lg text-gold">
                  {catalog.displayArtist}
                  {catalog.channelName ? (
                    <span className="text-xs font-body text-cream/60 ml-2">
                      (+ {catalog.channelName})
                    </span>
                  ) : null}
                </h3>
                <p className="text-[11px] text-cream/70">
                  {catalog.wikiSummary} · Index: {catalog.usedCachedIndex ? 'Cached' : 'Fresh'} ·{' '}
                  {catalog.albums.length} release(s), {catalog.singles.length} single(s)
                </p>
              </div>

              <div className="flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  onClick={() =>
                    onOpenTagFixer(
                      artistFolder.trim() || catalog.artistFolder,
                      catalog.displayArtist
                    )
                  }
                  disabled={isDownloading}
                  className="px-2.5 py-1.5 text-xs rounded-sm border border-olive hover:border-gold bg-charcoal flex items-center gap-1.5 cursor-pointer"
                >
                  <Wrench className="size-3.5 text-gold" />
                  <span>Fix Folder Tags</span>
                </button>
                <button
                  type="button"
                  onClick={handleDownloadSelected}
                  disabled={isDownloading || totalSelected === 0}
                  className="px-3 py-1.5 text-xs rounded-sm bg-rust hover:bg-gold hover:text-charcoal font-semibold flex items-center gap-1.5 cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed transition-colors"
                >
                  <Download className="size-3.5" />
                  <span>Download Selected ({totalSelected})</span>
                </button>
              </div>
            </div>

            {catalog.indexWarning && (
              <div className="p-2 rounded-sm bg-rust/20 border border-rust/60 text-[11px] text-cream flex items-center gap-2">
                <AlertTriangle className="size-3.5 text-rust shrink-0" />
                <span>{catalog.indexWarning}</span>
              </div>
            )}

            <div className="flex flex-wrap items-center justify-between gap-2 pt-1 border-t border-olive/30 text-xs">
              <div className="flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  onClick={selectRecommended}
                  className="px-2 py-1 rounded-sm bg-charcoal hover:bg-olive/50 border border-olive/40 cursor-pointer"
                >
                  Select Recommended
                </button>
                <button
                  type="button"
                  onClick={selectMissing}
                  className="px-2 py-1 rounded-sm bg-charcoal hover:bg-olive/50 border border-olive/40 cursor-pointer"
                >
                  Select All Missing
                </button>
                <button
                  type="button"
                  onClick={clearSelection}
                  className="px-2 py-1 rounded-sm bg-charcoal hover:bg-olive/50 border border-olive/40 cursor-pointer"
                >
                  Clear
                </button>
                <label className="flex items-center gap-1.5 ml-2 cursor-pointer select-none">
                  <input
                    type="checkbox"
                    checked={showDubsReissues}
                    onChange={e => setShowDubsReissues(e.target.checked)}
                    className="accent-gold"
                  />
                  <span>Show Dubs & Reissues</span>
                </label>
              </div>

              <input
                type="text"
                value={filterText}
                onChange={e => setFilterText(e.target.value)}
                placeholder="Filter releases…"
                className="px-2.5 py-1 bg-charcoal border border-olive/50 rounded-sm outline-none text-xs w-44"
              />
            </div>
          </div>

          <div className="grid grid-cols-1 lg:grid-cols-2 gap-3">
            {/* Albums & EPs */}
            <div className="border border-olive/50 rounded-sm bg-charcoal/50 flex flex-col max-h-96">
              <div className="px-3 py-2 border-b border-olive/40 flex items-center justify-between text-xs uppercase tracking-wider text-gold font-semibold">
                <span className="flex items-center gap-1.5">
                  <Disc3 className="size-3.5" />
                  Albums & EPs ({visibleAlbums.length})
                </span>
                <span className="text-cream/60">{selectedAlbums.size} selected</span>
              </div>
              <div className="overflow-y-auto divide-y divide-olive/20">
                {visibleAlbums.map(item => {
                  const checked = selectedAlbums.has(item.key);
                  return (
                    <button
                      key={item.key}
                      type="button"
                      onClick={() => toggleItem('album', item.key)}
                      className={`w-full text-left px-3 py-2 flex items-start gap-2.5 hover:bg-olive/20 cursor-pointer transition-colors ${
                        checked ? 'bg-olive/15' : ''
                      }`}
                    >
                      {checked ? (
                        <CheckSquare className="size-4 text-gold shrink-0 mt-0.5" />
                      ) : (
                        <Square className="size-4 text-cream/40 shrink-0 mt-0.5" />
                      )}
                      <div className="flex-1 min-w-0">
                        <div className="flex items-center gap-1.5 flex-wrap">
                          {item.year && (
                            <span className="text-[11px] font-mono text-gold/90">{item.year}</span>
                          )}
                          <span className="text-xs font-medium truncate">{item.title}</span>
                          {item.kind === 'ep' && (
                            <span className="text-[10px] px-1 rounded bg-brown border border-olive/50">
                              EP
                            </span>
                          )}
                          {item.explicit && (
                            <span className="text-[10px] px-1 rounded bg-charcoal border border-cream/30">
                              E
                            </span>
                          )}
                          {item.wikiMatched && (
                            <span className="text-[10px] px-1 rounded bg-olive/30 text-gold">
                              Wiki
                            </span>
                          )}
                        </div>
                        {item.diskLocation && (
                          <p className="text-[10px] text-cream/55 truncate mt-0.5">
                            {item.diskLocation}
                          </p>
                        )}
                      </div>
                      <span
                        className={`text-[10px] px-1.5 py-0.5 rounded-sm shrink-0 ${statusBadgeClass(
                          item.status
                        )}`}
                      >
                        {formatStatusLabel(item.status)}
                      </span>
                    </button>
                  );
                })}
                {visibleAlbums.length === 0 && (
                  <p className="p-4 text-xs text-cream/50 text-center">
                    No matching albums or EPs.
                  </p>
                )}
              </div>
            </div>

            {/* Singles */}
            <div className="border border-olive/50 rounded-sm bg-charcoal/50 flex flex-col max-h-96">
              <div className="px-3 py-2 border-b border-olive/40 flex items-center justify-between text-xs uppercase tracking-wider text-gold font-semibold">
                <span className="flex items-center gap-1.5">
                  <Music className="size-3.5" />
                  Singles ({visibleSingles.length})
                </span>
                <span className="text-cream/60">{selectedSingles.size} selected</span>
              </div>
              <div className="overflow-y-auto divide-y divide-olive/20">
                {visibleSingles.map(item => {
                  const checked = selectedSingles.has(item.key);
                  return (
                    <button
                      key={item.key}
                      type="button"
                      onClick={() => toggleItem('single', item.key)}
                      className={`w-full text-left px-3 py-2 flex items-start gap-2.5 hover:bg-olive/20 cursor-pointer transition-colors ${
                        checked ? 'bg-olive/15' : ''
                      }`}
                    >
                      {checked ? (
                        <CheckSquare className="size-4 text-gold shrink-0 mt-0.5" />
                      ) : (
                        <Square className="size-4 text-cream/40 shrink-0 mt-0.5" />
                      )}
                      <div className="flex-1 min-w-0">
                        <div className="flex items-center gap-1.5 flex-wrap">
                          {item.year && (
                            <span className="text-[11px] font-mono text-gold/90">{item.year}</span>
                          )}
                          <span className="text-xs font-medium truncate">{item.title}</span>
                          {item.explicit && (
                            <span className="text-[10px] px-1 rounded bg-charcoal border border-cream/30">
                              E
                            </span>
                          )}
                          {item.wikiMatched && (
                            <span className="text-[10px] px-1 rounded bg-olive/30 text-gold">
                              Wiki
                            </span>
                          )}
                        </div>
                        {item.diskLocation && (
                          <p className="text-[10px] text-cream/55 truncate mt-0.5">
                            {item.diskLocation}
                          </p>
                        )}
                      </div>
                      <span
                        className={`text-[10px] px-1.5 py-0.5 rounded-sm shrink-0 ${statusBadgeClass(
                          item.status
                        )}`}
                      >
                        {formatStatusLabel(item.status)}
                      </span>
                    </button>
                  );
                })}
                {visibleSingles.length === 0 && (
                  <p className="p-4 text-xs text-cream/50 text-center">No matching singles.</p>
                )}
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
