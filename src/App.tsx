import { Suspense, lazy, useCallback, useState } from 'react';
import { AnimatePresence } from 'motion/react';
import { Disc3, Search, Wrench } from 'lucide-react';
import MediaPlayer from './components/MediaPlayer';
import { NetworkSpeedControl } from './components/NetworkSpeedControl';
import SingleFlowView from './components/steps/SingleFlowView';
import { useReleaseNotesCheck } from './hooks/useReleaseNotesCheck';
import type { Track } from './types';

const CatalogView = lazy(() => import('./components/CatalogView'));
const TagFixerView = lazy(() => import('./components/TagFixerView'));
const ReleaseNotesDialog = lazy(() =>
  import('./components/ReleaseNotesDialog').then(m => ({ default: m.ReleaseNotesDialog }))
);

export type AppMode = 'single' | 'catalog' | 'tagfix';

export default function App() {
  const [appMode, setAppMode] = useState<AppMode>('single');
  const [visitedModes, setVisitedModes] = useState<Set<AppMode>>(() => new Set(['single']));
  const [tagFixTarget, setTagFixTarget] = useState<{ folder?: string; artist?: string }>({});
  const [playingTrack, setPlayingTrack] = useState<Track | null>(null);
  const { releaseNotes, dismissReleaseNotes } = useReleaseNotesCheck();

  const selectMode = useCallback((mode: AppMode) => {
    setAppMode(mode);
    setVisitedModes(prev => (prev.has(mode) ? prev : new Set(prev).add(mode)));
  }, []);

  const handlePlayTrack = useCallback((track: Track) => {
    setPlayingTrack(prev => (prev?.id === track.id ? null : track));
  }, []);

  const handleClosePlayer = useCallback(() => setPlayingTrack(null), []);

  const handleOpenTagFixer = useCallback(
    (folder: string, artistName?: string) => {
      setTagFixTarget({ folder, artist: artistName });
      selectMode('tagfix');
    },
    [selectMode]
  );

  return (
    <div className="flex flex-col flex-1 min-h-0 w-full relative">
      <div className="flex flex-col flex-1 min-h-0 relative w-full z-10">
        <div className="flex flex-wrap items-center justify-between gap-2 mb-2 shrink-0 relative z-30">
          <div className="flex items-center gap-1.5 bg-charcoal/80 border-2 border-olive rounded-sm p-1 w-fit shrink-0">
            <button
              type="button"
              onClick={() => selectMode('single')}
              className={`px-3 py-1.5 rounded-sm text-xs uppercase tracking-wider flex items-center gap-1.5 cursor-pointer transition-colors ${
                appMode === 'single'
                  ? 'bg-olive text-gold font-semibold'
                  : 'text-cream/70 hover:text-cream'
              }`}
            >
              <Search className="size-3.5" />
              <span>Link / Search</span>
            </button>
            <button
              type="button"
              onClick={() => selectMode('catalog')}
              className={`px-3 py-1.5 rounded-sm text-xs uppercase tracking-wider flex items-center gap-1.5 cursor-pointer transition-colors ${
                appMode === 'catalog'
                  ? 'bg-olive text-gold font-semibold'
                  : 'text-cream/70 hover:text-cream'
              }`}
            >
              <Disc3 className="size-3.5" />
              <span>Artist Catalog</span>
            </button>
            <button
              type="button"
              onClick={() => selectMode('tagfix')}
              className={`px-3 py-1.5 rounded-sm text-xs uppercase tracking-wider flex items-center gap-1.5 cursor-pointer transition-colors ${
                appMode === 'tagfix'
                  ? 'bg-olive text-gold font-semibold'
                  : 'text-cream/70 hover:text-cream'
              }`}
            >
              <Wrench className="size-3.5" />
              <span>Fix Folder Tags</span>
            </button>
          </div>

          <NetworkSpeedControl />
        </div>

        <div className="w-full relative flex-1 min-h-0 overflow-hidden">
          <div className={appMode === 'single' ? 'h-full' : 'hidden'}>
            <SingleFlowView onPlayTrack={handlePlayTrack} activeTrackId={playingTrack?.id} />
          </div>

          {visitedModes.has('catalog') && (
            <div
              className={
                appMode === 'catalog'
                  ? 'h-full bg-charcoal/70 rounded-sm overflow-hidden'
                  : 'hidden'
              }
            >
              <Suspense fallback={null}>
                <CatalogView
                  onOpenTagFixer={handleOpenTagFixer}
                  onPlayTrack={handlePlayTrack}
                  activeTrackId={playingTrack?.id}
                />
              </Suspense>
            </div>
          )}

          {visitedModes.has('tagfix') && (
            <div
              className={
                appMode === 'tagfix' ? 'h-full bg-charcoal/70 rounded-sm overflow-hidden' : 'hidden'
              }
            >
              <Suspense fallback={null}>
                <TagFixerView
                  initialFolder={tagFixTarget.folder}
                  initialArtist={tagFixTarget.artist}
                />
              </Suspense>
            </div>
          )}
        </div>
      </div>

      <AnimatePresence>
        {playingTrack && <MediaPlayer track={playingTrack} onClose={handleClosePlayer} />}
      </AnimatePresence>

      {releaseNotes && (
        <Suspense fallback={null}>
          <ReleaseNotesDialog release={releaseNotes} onDismiss={dismissReleaseNotes} />
        </Suspense>
      )}
    </div>
  );
}
