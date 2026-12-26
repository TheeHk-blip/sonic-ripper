import { memo, useState } from 'react';
import {
  AlertTriangle,
  Disc3,
  Download,
  FolderOpen,
  Music,
  RefreshCw,
  Search,
  Sliders,
  Wrench,
  X,
} from 'lucide-react';
import type { CatalogItem, Track } from '../types';
import { useAppSettings } from '../context/AppSettingsContext';
import { useCatalog } from '../hooks/useCatalog';
import { useVirtualizer } from '../lib/useVirtualizer';
import SettingsPanel from './SettingsPanel';
import ProgressBar from './ui/ProgressBar';
import CatalogAlbumRow from './catalog/CatalogAlbumRow';
import CatalogSingleRow from './catalog/CatalogSingleRow';

interface CatalogViewProps {
  onOpenTagFixer: (folder: string, artistName?: string) => void;
  onPlayTrack: (track: Track) => void;
  activeTrackId?: string | null;
}

function albumOwnsTrack(
  item: CatalogItem,
  resolvedVideoId: string | undefined,
  activeTrackId: string | null | undefined
): boolean {
  if (!activeTrackId) return false;
  if (item.videoId === activeTrackId || resolvedVideoId === activeTrackId) return true;
  return Boolean(item.tracks?.some(t => t.videoId === activeTrackId));
}

function CatalogView({ onOpenTagFixer, onPlayTrack, activeTrackId }: CatalogViewProps) {
  const { settings } = useAppSettings();
  const [showSettingsDrawer, setShowSettingsDrawer] = useState(false);

  const {
    artist,
    setArtist,
    ytmChannel,
    setYtmChannel,
    artistFolder,
    setArtistFolder,
    refreshIndex,
    setRefreshIndex,
    showDubsReissues,
    setShowDubsReissues,
    explicitPreference,
    setExplicitPreference,
    filterText,
    setFilterText,
    isDiscovering,
    isDownloading,
    isCancelling,
    error,
    setError,
    progress,
    progressPercent,
    catalog,
    catalogArtist,
    selectedAlbums,
    selectedSingles,
    expandedAlbums,
    lastResult,
    resolvedVideoIds,
    resolvingPreviewKey,
    visibleAlbums,
    visibleSingles,
    getAlbumKey,
    totalSelected,
    handlePickFolder,
    handleDiscover,
    playVideoPreview,
    handlePreviewItem,
    toggleItem,
    toggleExpandAlbum,
    selectRecommended,
    selectMissing,
    clearSelection,
    handleDownloadSelected,
    handleCancel,
  } = useCatalog(onPlayTrack);

  const {
    containerRef: albumsContainerRef,
    virtualItems: albumVirtualItems,
    paddingTop: albumsPaddingTop,
    paddingBottom: albumsPaddingBottom,
    measureElement: measureAlbumElement,
  } = useVirtualizer({
    count: visibleAlbums.length,
    itemHeight: 58,
    overscan: 6,
    getItemKey: getAlbumKey,
  });

  const {
    containerRef: singlesContainerRef,
    virtualItems: singleVirtualItems,
    paddingTop: singlesPaddingTop,
    paddingBottom: singlesPaddingBottom,
  } = useVirtualizer({
    count: visibleSingles.length,
    itemHeight: 58,
    overscan: 6,
    fixedHeight: true,
  });

  return (
    <div className="h-full overflow-y-auto p-4 md:p-5 space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <span className="uppercase font-display text-rust font-bold block">Artist Catalog</span>
          <p className="text-xs text-cream/70 mt-0.5">
            Discover YouTube Music releases &amp; Wikipedia discographies, skip duplicates, and save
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
              Format, Folder &amp; YouTube Cookies
            </span>
            <button
              type="button"
              onClick={() => setShowSettingsDrawer(false)}
              className="text-cream/70 hover:text-cream cursor-pointer"
            >
              <X className="size-4" />
            </button>
          </div>
          <SettingsPanel />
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
              placeholder="Artist name, @handle, or UC... channel"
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

          <div className="flex flex-wrap items-center gap-4">
            <label className="flex items-center gap-1.5 cursor-pointer select-none">
              <input
                type="checkbox"
                checked={explicitPreference === 'skipExplicit'}
                onChange={e =>
                  void setExplicitPreference(e.target.checked ? 'skipExplicit' : 'keepAll')
                }
                disabled={isDiscovering || isDownloading}
                className="accent-gold"
              />
              <span>Skip Explicit Duplicates</span>
            </label>
            <label className="flex items-center gap-1.5 cursor-pointer select-none">
              <input
                type="checkbox"
                checked={explicitPreference === 'skipClean'}
                onChange={e =>
                  void setExplicitPreference(e.target.checked ? 'skipClean' : 'keepAll')
                }
                disabled={isDiscovering || isDownloading}
                className="accent-gold"
              />
              <span>Skip Clean / Radio Edit Duplicates</span>
            </label>
            <label className="flex items-center gap-1.5 cursor-pointer select-none">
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
                  <span>Show Dubs &amp; Reissues</span>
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
            <div className="border border-olive/50 rounded-sm bg-charcoal/50 flex flex-col max-h-96">
              <div className="px-3 py-2 border-b border-olive/40 flex items-center justify-between text-xs uppercase tracking-wider text-gold font-semibold">
                <span className="flex items-center gap-1.5">
                  <Disc3 className="size-3.5" />
                  Albums &amp; EPs ({visibleAlbums.length})
                </span>
                <span className="text-cream/60">{selectedAlbums.size} selected</span>
              </div>
              <div className="overflow-y-auto">
                <div ref={albumsContainerRef} className="divide-y divide-olive/20">
                  <div style={{ height: albumsPaddingTop, flexShrink: 0 }} />
                  {albumVirtualItems.map(index => {
                    const item = visibleAlbums[index];
                    if (!item) return null;
                    const resolvedVid = resolvedVideoIds[item.key];
                    return (
                      <CatalogAlbumRow
                        key={item.key}
                        item={item}
                        index={index}
                        checked={selectedAlbums.has(item.key)}
                        expanded={expandedAlbums.has(item.key)}
                        resolvedVideoId={resolvedVid}
                        isResolving={resolvingPreviewKey === item.key}
                        activeTrackId={
                          albumOwnsTrack(item, resolvedVid, activeTrackId) ? activeTrackId : null
                        }
                        catalogArtist={catalogArtist}
                        measureElement={measureAlbumElement}
                        onToggleSelect={toggleItem}
                        onToggleExpand={toggleExpandAlbum}
                        onPreviewItem={handlePreviewItem}
                        onPlayVideo={playVideoPreview}
                      />
                    );
                  })}
                  <div style={{ height: albumsPaddingBottom, flexShrink: 0 }} />
                </div>
                {visibleAlbums.length === 0 && (
                  <p className="p-4 text-xs text-cream/50 text-center">
                    No matching albums or EPs.
                  </p>
                )}
              </div>
            </div>

            <div className="border border-olive/50 rounded-sm bg-charcoal/50 flex flex-col max-h-96">
              <div className="px-3 py-2 border-b border-olive/40 flex items-center justify-between text-xs uppercase tracking-wider text-gold font-semibold">
                <span className="flex items-center gap-1.5">
                  <Music className="size-3.5" />
                  Singles ({visibleSingles.length})
                </span>
                <span className="text-cream/60">{selectedSingles.size} selected</span>
              </div>
              <div className="overflow-y-auto">
                <div ref={singlesContainerRef} className="divide-y divide-olive/20">
                  <div style={{ height: singlesPaddingTop, flexShrink: 0 }} />
                  {singleVirtualItems.map(index => {
                    const item = visibleSingles[index];
                    if (!item) return null;
                    const resolvedVid = resolvedVideoIds[item.key];
                    const singleVid = item.videoId ?? resolvedVid ?? null;
                    return (
                      <CatalogSingleRow
                        key={item.key}
                        item={item}
                        checked={selectedSingles.has(item.key)}
                        resolvedVideoId={resolvedVid}
                        isResolving={resolvingPreviewKey === item.key}
                        isPlaying={Boolean(singleVid && activeTrackId === singleVid)}
                        onToggleSelect={toggleItem}
                        onPreviewItem={handlePreviewItem}
                      />
                    );
                  })}
                  <div style={{ height: singlesPaddingBottom, flexShrink: 0 }} />
                </div>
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

export default memo(CatalogView);
