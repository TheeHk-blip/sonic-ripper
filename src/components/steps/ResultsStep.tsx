import { memo, useMemo, useState } from 'react';
import { motion } from 'motion/react';
import { AlertCircle, Archive, FolderCheck, FolderPlus, RefreshCw, X } from 'lucide-react';
import type { AnalysisResult } from '../../hooks/useAnalyzeSource';
import { useTrackDownloads } from '../../hooks/useTrackDownloads';
import { overallTrackProgress } from '../../lib/progress';
import { useVirtualizer } from '../../lib/useVirtualizer';
import type { Track } from '../../types';
import TrackRow from '../TrackRow';
import TrackListHeader from '../TrackListHeader';
import ProgressBar from '../ui/ProgressBar';

const ESTIMATED_TRACK_ROW_HEIGHT = 110;

interface ResultsStepProps {
  analysis: AnalysisResult;
  onBack: () => void;
  onStartOver: () => void;
  onPlayTrack: (track: Track) => void;
  activeTrackId?: string | null;
}

function ResultsStep({
  analysis,
  onBack,
  onStartOver,
  onPlayTrack,
  activeTrackId,
}: ResultsStepProps) {
  const { isPlaylist, playlistName, isAlbum } = analysis;
  const [error, setError] = useState<string | null>(null);

  const {
    tracks,
    isBatchDownloading,
    isFolderDownloading,
    folderProgressText,
    isCancellingBatch,
    handleDownloadSingle,
    handleCancelSingle,
    handleDownloadAll,
    handleCancelBatch,
    handleDownloadToFolder,
  } = useTrackDownloads({
    initialTracks: analysis.tracks,
    playlistName,
    isAlbum,
    onError: setError,
  });

  const batchProgress = useMemo(() => {
    if (!isBatchDownloading || tracks.length === 0) return 0;
    const avg =
      tracks.reduce((sum, t) => sum + overallTrackProgress(t.status, t.progress), 0) /
      tracks.length;
    return Math.round(avg);
  }, [tracks, isBatchDownloading]);

  const { containerRef, virtualItems, paddingTop, paddingBottom } = useVirtualizer({
    count: tracks.length,
    itemHeight: ESTIMATED_TRACK_ROW_HEIGHT,
    fixedHeight: true,
  });

  const busy = isBatchDownloading || isFolderDownloading;

  return (
    <motion.div
      key="step-results"
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      transition={{ duration: 0.4, ease: 'easeOut' }}
      className="h-full"
    >
      <div className="flex flex-col px-2.5 pb-3 h-full overflow-y-auto">
        <div className="flex items-center justify-between my-2.5 px-2 py-1 rounded-sm sticky top-0 z-10 bg-charcoal/95">
          <button
            type="button"
            onClick={onBack}
            disabled={busy}
            className="text-xs bg-olive p-2 scale-98 hover:scale-100 rounded-md uppercase tracking-[0.2em] transition-all duration-300 cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed"
          >
            ← Back
          </button>
          <button
            type="button"
            onClick={onStartOver}
            disabled={busy}
            className="text-xs p-2 bg-rust scale-98 hover:scale-100 rounded-md uppercase tracking-[0.2em] transition-all duration-300 cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed"
          >
            Start over
          </button>
        </div>

        <motion.section initial={{ opacity: 0 }} animate={{ opacity: 1 }} className="mt-1">
          <div className="sticky top-9.5 p-2 rounded-sm bg-charcoal/95 z-10">
            {error && (
              <div className="mb-2 p-2.5 rounded-sm bg-rust/20 border border-rust text-xs flex items-start gap-2">
                <AlertCircle className="size-4 text-rust shrink-0 mt-0.5" />
                <p className="flex-1 leading-normal">{error}</p>
                <button
                  type="button"
                  onClick={() => setError(null)}
                  aria-label="Dismiss error"
                  className="text-cream/60 hover:text-cream cursor-pointer"
                >
                  <X className="size-3.5" />
                </button>
              </div>
            )}

            {isPlaylist && (
              <div className="rounded-none flex flex-col md:flex-row md:items-center md:justify-between gap-4">
                <div className="text-left md:items-start">
                  <h4 className="text uppercase tracking-[0.3em]">Batch Download Options</h4>
                  <p className="text-[11px] md:text-sm text-rust mt-1">
                    Export all {tracks.length} tracks with embedded ID3 tags, artwork, and your
                    custom naming pattern.
                  </p>
                </div>

                <div className="flex flex-row items-start justify-between gap-3">
                  <button
                    type="button"
                    onClick={handleDownloadToFolder}
                    disabled={busy}
                    className="p-2 border-2 border-gold hover:bg-gold rounded-md text-xs uppercase tracking-[0.15em] transition-colors duration-300 flex items-center justify-center gap-2 cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed disabled:hover:bg-transparent"
                    title="Select a directory on your machine to save all tagged audio files directly into that folder"
                  >
                    {isFolderDownloading ? (
                      <RefreshCw className="size-3 animate-spin" />
                    ) : (
                      <FolderPlus className="size-4 text-cream" />
                    )}
                    <span>Save to Folder</span>
                  </button>

                  <button
                    type="button"
                    onClick={handleDownloadAll}
                    disabled={busy}
                    className="p-2 border-2 border-rust hover:bg-rust text-xs rounded-md uppercase tracking-[0.2em] transition-colors duration-300 flex items-center justify-center gap-2 cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed disabled:hover:bg-transparent"
                    title="Download a single .ZIP archive containing all tagged tracks and folders"
                  >
                    {isBatchDownloading ? (
                      <RefreshCw className="size-3 animate-spin" />
                    ) : (
                      <Archive className="size-4 text-cream" />
                    )}
                    <span>Save as ZIP</span>
                  </button>
                </div>
              </div>
            )}

            {isFolderDownloading && (
              <div className="bg-olive/35 p-2 md:p-5 rounded-md my-2 items-center">
                <div className="flex items-center justify-between text-xs font-bold tracking-widest text-brand uppercase my-0.5">
                  <span className="flex items-center text-charcoal gap-2">
                    <FolderCheck className="size-5 animate-pulse" />
                    Saving directly into your selected folder...
                  </span>
                  <button
                    type="button"
                    onClick={handleCancelBatch}
                    disabled={isCancellingBatch}
                    className="flex items-center gap-1 text-[10px] px-2 py-1 rounded-sm bg-charcoal text-cream hover:bg-rust transition-colors cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed disabled:hover:bg-charcoal"
                  >
                    <X className="size-3" />
                    {isCancellingBatch ? 'Cancelling…' : 'Cancel'}
                  </button>
                </div>
                <p className="text-xs text-gold">{folderProgressText}</p>
              </div>
            )}

            {isBatchDownloading && (
              <div className="bg-olive/35 p-2 md:p-5 rounded-md my-2 items-center">
                <div className="flex items-center justify-between text-xs font-bold tracking-widest text-brand uppercase my-0.5">
                  <span className="flex items-center text-charcoal gap-2">
                    <RefreshCw className="size-5 animate-spin" />
                    Transcoding, tagging, and archiving tracks into ZIP...
                  </span>
                  <div className="flex items-center gap-3">
                    <span>{batchProgress}%</span>
                    <button
                      type="button"
                      onClick={handleCancelBatch}
                      disabled={isCancellingBatch}
                      className="flex items-center gap-1 text-[10px] px-2 py-1 rounded-sm bg-charcoal text-cream hover:bg-rust transition-colors cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed disabled:hover:bg-charcoal"
                    >
                      <X className="size-3" />
                      {isCancellingBatch ? 'Cancelling…' : 'Cancel'}
                    </button>
                  </div>
                </div>
                <ProgressBar
                  value={batchProgress}
                  heightClassName="h-2"
                  trackClassName="bg-charcoal rounded-none"
                  fillClassName="bg-rust"
                  transitionClassName="transition-transform duration-100"
                />
                <p className="text-[9px] mt-2 uppercase tracking-wide">
                  Tracks are tagged with metadata, covers, and organized inside your archive.
                </p>
              </div>
            )}
          </div>

          <TrackListHeader trackCount={tracks.length} playlistName={playlistName} />
          <div ref={containerRef}>
            <div style={{ height: paddingTop, flexShrink: 0 }} />
            {virtualItems.map(index => {
              const track = tracks[index];
              if (!track) return null;
              return (
                <TrackRow
                  key={track.id}
                  track={track}
                  index={index}
                  onDownloadSingle={handleDownloadSingle}
                  onCancelSingle={handleCancelSingle}
                  onPlayTrack={onPlayTrack}
                  isActive={activeTrackId === track.id}
                  isBatchDownloading={isBatchDownloading}
                  isFolderDownloading={isFolderDownloading}
                />
              );
            })}
            <div style={{ height: paddingBottom, flexShrink: 0 }} />
          </div>
        </motion.section>
      </div>
    </motion.div>
  );
}

export default memo(ResultsStep);
