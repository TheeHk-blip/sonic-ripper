import React, { useCallback, useState, useEffect, useMemo, useRef } from 'react';
import { motion, AnimatePresence } from 'motion/react';
import {
  AlertCircle,
  Sparkles,
  RefreshCw,
  FolderPlus,
  FolderCheck,
  Archive,
  AudioLines,
  Search,
  ArrowRight,
  X,
  Disc3,
  Wrench,
} from 'lucide-react';
import SettingsPanel from './components/SettingsPanel';
import CatalogView from './components/CatalogView';
import TagFixerView from './components/TagFixerView';
import MediaPlayer from './components/MediaPlayer';
import StepProgress, { FlowStep } from './components/StepProgress';
import { Track, DownloadSettings, getErrorCode, isAppErrorPayload } from './types';
import { listen } from '@tauri-apps/api/event';
import {
  analyzeSpotify as analyzeLink,
  downloadTrack,
  downloadBatch,
  cancelDownload,
  cancelBatch,
  getSettings,
  pickDownloadFolder,
  setYoutubeCookies,
  setYoutubeCookiesFromBrowser,
} from './lib/api';
import { useVirtualizer } from './lib/useVirtualizer';
import TrackRow from './components/TrackRow';
import TrackListHeader from './components/TrackListHeader';
import { SpotifyPathfinderSettings } from './components/PathFinderSettings';
import { ReleaseNotesDialog } from './components/ReleaseNotesDialog';
import { NetworkSpeedControl } from './components/NetworkSpeedControl';

function friendlyError(err: unknown): string {
  const code = getErrorCode(err);
  const raw = isAppErrorPayload(err)
    ? err.error
    : err instanceof Error
      ? err.message
      : String(err ?? '');

  if (code === 'YOUTUBE_BOT_DETECTED') {
    return 'YouTube blocked this as a bot check. Try turning on cookies (browser profile or pasted) in Settings, then retry.';
  }
  if (code === 'TRACK_NOT_FOUND') {
    return "Couldn't find a YouTube match for this track.";
  }
  if (code === 'FORBIDDEN') {
    return "You're not authenticated. Extract cookies or paste in settings";
  }
  if (code === 'UNSUPPORTED_LINK') {
    return raw;
  }
  if (raw.includes('No download folder is set')) {
    return 'Choose a download folder in Settings before downloading.';
  }
  if (raw.includes('Failed to parse Spotify URL') || raw.includes('SpotifyParseFailed')) {
    return "That doesn't look like a valid link — double-check the URL.";
  }
  if (raw.includes('Network error')) {
    return 'Network error — check your connection and try again.';
  }
  if (raw.toLowerCase().includes('ffmpeg')) {
    return 'Something went wrong converting or tagging this file.';
  }
  if (raw.toLowerCase().includes('yt-dlp')) {
    return 'The downloader ran into an unexpected error fetching this track. Try again later';
  }
  return 'Something wrong happened. Try again';
}

const PROGRESS_PHASE_ORDER: Record<string, number> = {
  downloading: 0,
  transcoding: 1,
  tagging: 2,
};

function overallTrackProgress(status: string, percent: number): number {
  if (status === 'completed') return 100;
  const phaseIndex = PROGRESS_PHASE_ORDER[status];
  if (phaseIndex === undefined) return percent;
  const phaseSpan = 100 / 3;
  return Math.min(100, phaseIndex * phaseSpan + (percent / 100) * phaseSpan);
}

export type AppMode = 'single' | 'catalog' | 'tagfix';

export default function App() {
  const [appMode, setAppMode] = useState<AppMode>('single');
  const [tagFixTarget, setTagFixTarget] = useState<{ folder?: string; artist?: string }>({});
  const [step, setStep] = useState<FlowStep>('source');
  const [sourceInput, setSourceInput] = useState('');
  const [isAnalyzing, setIsAnalyzing] = useState(false);
  const [analyzeProgress, setAnalyzeProgress] = useState<{
    completed: number;
    total: number;
  } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [tracks, setTracks] = useState<Track[]>([]);
  const [playlistName, setPlaylistName] = useState<string>('');
  const [isAlbum, setIsAlbum] = useState<boolean>(false);
  const [isPlaylist, setIsPlaylist] = useState(false);
  const [playingTrack, setPlayingTrack] = useState<Track | null>(null);
  const [settings, setSettings] = useState<DownloadSettings>({
    format: 'flac',
    bitrate: 'lossless',
    saveInFolder: true,
    skipMissingTracks: true,
    namingPattern: 'number_artist_title',
    embedId3Tags: true,
    folderNamingPattern: 'album_artist',
  });
  const [isBatchDownloading, setIsBatchDownloading] = useState(false);

  const analyzePercent = useMemo(() => {
    if (!analyzeProgress || analyzeProgress.total <= 1) return null;
    return Math.min(100, Math.round((analyzeProgress.completed / analyzeProgress.total) * 100));
  }, [analyzeProgress]);

  const batchProgress = useMemo(() => {
    if (!isBatchDownloading || tracks.length === 0) return 0;
    const avg =
      tracks.reduce((sum, t) => sum + overallTrackProgress(t.status, t.progress), 0) /
      tracks.length;
    return Math.round(avg);
  }, [tracks, isBatchDownloading]);

  const [isFolderDownloading, setIsFolderDownloading] = useState(false);
  const [folderProgressText, setFolderProgressText] = useState('');
  const [isCancellingBatch, setIsCancellingBatch] = useState(false);

  const estimatedItemHeight = 110;
  const { containerRef, virtualItems, paddingTop, paddingBottom, measureElement } = useVirtualizer({
    count: tracks.length,
    itemHeight: estimatedItemHeight,
  });

  useEffect(() => {
    type ProgressEvent = {
      trackId: string;
      phase: 'downloading' | 'transcoding' | 'tagging';
      percent: number;
      stream: 'video' | 'audio';
    };
    const pending = new Map<string, ProgressEvent>();
    let rafId: number | null = null;
    let active = true;

    const flush = () => {
      rafId = null;
      if (!active || pending.size === 0) return;
      const snapshot = new Map(pending);
      pending.clear();
      setTracks(prev => {
        let changed = false;
        const next = prev.map(t => {
          const upd = snapshot.get(t.id);
          if (!upd) return t;
          if (t.status === upd.phase && t.progress === upd.percent) return t;
          changed = true;
          return { ...t, status: upd.phase, progress: upd.percent };
        });
        return changed ? next : prev;
      });
    };

    const unlistenPromise = listen<ProgressEvent>('track-progress', event => {
      if (!active) return;
      pending.set(event.payload.trackId, event.payload);
      if (rafId === null) {
        rafId = requestAnimationFrame(flush);
      }
    }).catch(err => {
      console.error('[track-progress] failed to subscribe to progress events:', err);
      return undefined;
    });

    return () => {
      active = false;
      if (rafId !== null) cancelAnimationFrame(rafId);
      unlistenPromise.then(unlisten => unlisten?.());
    };
  }, []);

  useEffect(() => {
    let active = true;
    const unlistenPromise = listen<{ completed: number; total: number }>(
      'analyze-progress',
      event => {
        if (active) setAnalyzeProgress(event.payload);
      }
    ).catch(err => {
      console.error('[analyze-progress] failed to subscribe to progress events:', err);
      return undefined;
    });

    return () => {
      active = false;
      unlistenPromise.then(unlisten => unlisten?.());
    };
  }, []);

  const cookieTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const browserTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const folderFinishTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const folderCancelRequested = useRef(false);

  const hydrated = useRef(false);

  useEffect(() => {
    return () => {
      if (cookieTimer.current) clearTimeout(cookieTimer.current);
      if (browserTimer.current) clearTimeout(browserTimer.current);
      if (folderFinishTimer.current) clearTimeout(folderFinishTimer.current);
    };
  }, []);

  useEffect(() => {
    getSettings()
      .then(s => {
        console.warn('[App] hydrate cookies:', !!s.youtubeCookies, s.cookiesFromBrowser);
        setSettings(prev => ({
          ...prev,
          youtubeCookies: s.youtubeCookies ?? prev.youtubeCookies,
          cookiesFromBrowser: s.cookiesFromBrowser ?? prev.cookiesFromBrowser,
        }));
      })
      .catch(err => console.error('[App] failed to load persisted cookies:', err))
      .finally(() => {
        hydrated.current = true;
      });
  }, []);

  const handleSettingsChange = useCallback(
    (next: DownloadSettings) => {
      const cookiesChanged = next.youtubeCookies !== settings.youtubeCookies;
      const browserChanged = next.cookiesFromBrowser !== settings.cookiesFromBrowser;
      setSettings(next);

      if (!hydrated.current) return;
      if (cookiesChanged) {
        if (cookieTimer.current) clearTimeout(cookieTimer.current);
        cookieTimer.current = setTimeout(() => {
          setYoutubeCookies(next.youtubeCookies ?? '').catch(err =>
            console.error('[App] failed to sync YouTube cookies:', err)
          );
        }, 400);
      }
      if (browserChanged) {
        if (browserTimer.current) clearTimeout(browserTimer.current);
        browserTimer.current = setTimeout(() => {
          setYoutubeCookiesFromBrowser(next.cookiesFromBrowser ?? '').catch(err =>
            console.error('[App] failed to sync cookies-from-browser:', err)
          );
        }, 400);
      }
    },
    [settings.youtubeCookies, settings.cookiesFromBrowser]
  );

  const handlePlayTrack = useCallback((track: Track) => {
    setPlayingTrack(prev => (prev?.id === track.id ? null : track));
  }, []);

  const handleAnalyze = async (e: React.SubmitEvent) => {
    e.preventDefault();
    if (!sourceInput) {
      setError('Please paste a link or enter song search terms first.');
      return;
    }

    setIsAnalyzing(true);
    setError(null);
    setTracks([]);
    setPlaylistName('');
    setIsAlbum(false);
    setAnalyzeProgress(null);

    try {
      const data = await analyzeLink(sourceInput);

      if (data.type === 'playlist') {
        setIsPlaylist(true);
        setPlaylistName(data.playlistName);
        setIsAlbum(data.isAlbum);
        setTracks(
          data.tracks.map(t => ({
            ...t,
            status: 'idle',
            progress: 0,
          }))
        );
      } else {
        setIsPlaylist(false);
        setTracks([
          {
            ...data.track,
            status: 'idle',
            progress: 0,
          },
        ]);
      }
      setStep('configure');
    } catch (err) {
      console.error(err);
      setError(friendlyError(err) || 'Something went wrong. Please check your link and try again.');
    } finally {
      setIsAnalyzing(false);
    }
  };

  const settingsRef = useRef(settings);
  useEffect(() => {
    settingsRef.current = settings;
  }, [settings]);

  const handleDownloadSingle = useCallback(async (trackToDownload: Track) => {
    const s = settingsRef.current;
    setTracks(prev =>
      prev.map(t =>
        t.id === trackToDownload.id
          ? { ...t, status: 'scraping', progress: 0, error: undefined }
          : t
      )
    );

    try {
      await downloadTrack(trackToDownload, {
        format: s.format,
        bitrate: s.bitrate,
        sampleRate: s.sampleRate,
        videoQuality: s.videoQuality,
        namingPattern: s.namingPattern || 'artist_title',
        embedId3Tags: s.embedId3Tags !== false,
      });

      setTracks(prev =>
        prev.map(t =>
          t.id === trackToDownload.id ? { ...t, status: 'completed', progress: 100 } : t
        )
      );
    } catch (err) {
      console.error(`Download failed for "${trackToDownload.title}":`, err);
      if (getErrorCode(err) === 'CANCELLED') {
        setTracks(prev =>
          prev.map(t =>
            t.id === trackToDownload.id ? { ...t, status: 'cancelled', progress: 0 } : t
          )
        );
        return;
      }
      const message = friendlyError(err);
      setTracks(prev =>
        prev.map(t =>
          t.id === trackToDownload.id
            ? { ...t, status: 'failed', progress: 0, error: message || 'Failed to process track.' }
            : t
        )
      );
    }
  }, []);

  const handleCancelSingle = useCallback(async (track: Track) => {
    try {
      await cancelDownload(track.id);
    } catch (err) {
      console.error(`Failed to cancel "${track.title}":`, err);
    }
  }, []);

  const handleDownloadAll = async () => {
    if (tracks.length === 0) return;

    setIsBatchDownloading(true);
    setTracks(prev =>
      prev.map(t => ({
        ...t,
        status: 'scraping',
        progress: 0,
        error: undefined,
      }))
    );

    try {
      await downloadBatch(tracks, {
        format: settings.format,
        bitrate: settings.bitrate,
        playlistName: playlistName,
        sampleRate: settings.sampleRate,
        videoQuality: settings.videoQuality,
        skipMissingTracks: settings.skipMissingTracks,
        namingPattern: settings.namingPattern || 'artist_title',
        embedId3Tags: settings.embedId3Tags !== false,
        folderNamingPattern: isAlbum ? settings.folderNamingPattern || 'album_artist' : undefined,
        isAlbum: isAlbum,
        concurrency: settings.concurrency,
      });

      setTracks(prev => prev.map(t => ({ ...t, status: 'completed', progress: 100 })));
    } catch (err) {
      console.error('Batch download failed:', err);
      if (getErrorCode(err) === 'CANCELLED') {
        setTracks(prev =>
          prev.map(t => (t.status === 'completed' ? t : { ...t, status: 'cancelled', progress: 0 }))
        );
      } else {
        const message = friendlyError(err);
        setError(`Batch download failed: ${message}`);
        setTracks(prev => prev.map(t => ({ ...t, status: 'failed', progress: 0 })));
      }
    } finally {
      setIsBatchDownloading(false);
      setIsCancellingBatch(false);
    }
  };

  const handleCancelBatch = async () => {
    folderCancelRequested.current = true;
    setIsCancellingBatch(true);
    try {
      await cancelBatch(tracks.map(t => t.id));
    } catch (err) {
      console.error('Failed to cancel batch download:', err);
      setIsCancellingBatch(false);
    }
  };

  const handleDownloadToFolder = async () => {
    if (tracks.length === 0) return;
    if (folderFinishTimer.current) {
      clearTimeout(folderFinishTimer.current);
      folderFinishTimer.current = null;
    }

    try {
      const current = await getSettings();
      if (!current.downloadFolder) {
        const picked = await pickDownloadFolder();
        if (!picked || !picked.downloadFolder) return;
      }
    } catch (err) {
      setError('Could not read download settings: ' + (friendlyError(err) || 'unknown error.'));
      return;
    }

    folderCancelRequested.current = false;
    setIsFolderDownloading(true);
    setError(null);

    const tracksSnapshot = tracks;
    const settingsSnapshot = settings;
    const total = tracksSnapshot.length;
    let completedCount = 0;

    const collectionName =
      playlistName ||
      tracksSnapshot[0]?.album ||
      tracksSnapshot[0]?.year ||
      (tracksSnapshot[0]?.artist ? `${tracksSnapshot[0].artist} - Album` : 'Unknown Album');
    const FOLDER_DOWNLOAD_CONCURRENCY = settingsSnapshot.concurrency ?? 6;

    let nextIndex = 0;
    let stopRequested = false;

    const runNext = async (): Promise<void> => {
      while (!stopRequested && !folderCancelRequested.current) {
        const i = nextIndex++;
        if (i >= total) return;

        const track = tracksSnapshot[i];
        setTracks(prev =>
          prev.map(t => (t.id === track.id ? { ...t, status: 'scraping', progress: 0 } : t))
        );

        try {
          await downloadTrack(track, {
            format: settingsSnapshot.format,
            bitrate: settingsSnapshot.bitrate,
            sampleRate: settingsSnapshot.sampleRate,
            videoQuality: settingsSnapshot.videoQuality,
            namingPattern: settingsSnapshot.namingPattern || 'artist_title',
            embedId3Tags: settingsSnapshot.embedId3Tags !== false,
            albumFolder: total > 1 ? collectionName : undefined,
            folderNamingPattern: isAlbum
              ? settingsSnapshot.folderNamingPattern || 'album_artist'
              : undefined,
            albumName: isAlbum ? collectionName : undefined,
            isAlbum: isAlbum,
            workerShare: Math.min(FOLDER_DOWNLOAD_CONCURRENCY, total),
          });

          completedCount++;
          setTracks(prev =>
            prev.map(t => (t.id === track.id ? { ...t, status: 'completed', progress: 100 } : t))
          );
        } catch (err) {
          console.error(`Folder download error on track ${track.title}:`, err);
          if (getErrorCode(err) === 'CANCELLED') {
            setTracks(prev =>
              prev.map(t => (t.id === track.id ? { ...t, status: 'cancelled', progress: 0 } : t))
            );
            stopRequested = true;
            return;
          }
          const message = friendlyError(err);
          setTracks(prev =>
            prev.map(t =>
              t.id === track.id ? { ...t, status: 'failed', progress: 0, error: message } : t
            )
          );
          if (!settingsSnapshot.skipMissingTracks) {
            stopRequested = true;
            setError(`Folder download stopped: ${message}`);
            return;
          }
        }

        setFolderProgressText(`Downloaded ${completedCount}/${total} tracks…`);
      }
    };

    const workerCount = Math.min(FOLDER_DOWNLOAD_CONCURRENCY, total);
    await Promise.all(Array.from({ length: workerCount }, runNext));

    setIsCancellingBatch(false);
    setFolderProgressText(
      folderCancelRequested.current
        ? `Cancelled after saving ${completedCount} of ${total} tracks.`
        : `Saved ${completedCount} of ${total} tracks to your configured download folder.`
    );
    folderFinishTimer.current = setTimeout(() => {
      folderFinishTimer.current = null;
      setIsFolderDownloading(false);
      setFolderProgressText('');
    }, 3000);
  };

  const [loadingPhraseIndex, setLoadingPhraseIndex] = useState(0);
  const loadingPhrases = [
    'Querying official registry database...',
    'Matching stream frequencies with metadata...',
    'Syncing high-fidelity 600x600px album art...',
    'Injecting catalog tagging descriptors...',
    'Finalizing raw audio buffers...',
    'Hang tight, large playlists take a while!',
  ];

  useEffect(() => {
    let interval: ReturnType<typeof setInterval>;
    if (isAnalyzing) {
      interval = setInterval(() => {
        setLoadingPhraseIndex(prev => (prev + 1) % loadingPhrases.length);
      }, 2500);
    }
    return () => clearInterval(interval);
  }, [isAnalyzing, loadingPhrases.length]);

  const goToSource = () => {
    setStep('source');
    setTracks([]);
    setPlaylistName('');
    setIsAlbum(false);
    setError(null);
  };

  const goToConfigure = () => setStep('configure');

  const goToResults = () => setStep('results');

  const handleOpenTagFixer = (folder: string, artistName?: string) => {
    setTagFixTarget({ folder, artist: artistName });
    setAppMode('tagfix');
  };

  return (
    <div className="flex flex-col flex-1 min-h-0 w-full relative">
      <div className="flex flex-col flex-1 min-h-0 relative w-full z-10">
        <div className="flex flex-wrap items-center justify-between gap-2 mb-2 shrink-0 relative z-30">
          <div className="flex items-center gap-1.5 bg-charcoal/80 border-2 border-olive rounded-sm p-1 w-fit shrink-0">
            <button
              type="button"
              onClick={() => setAppMode('single')}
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
              onClick={() => setAppMode('catalog')}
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
              onClick={() => setAppMode('tagfix')}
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

        {appMode === 'single' && (
          <div className="sticky top-0 z-20 mb-2 backdrop-blur-2xl rounded-2xl shrink-0">
            <StepProgress current={step} />
          </div>
        )}

        <div className="w-full relative flex-1 min-h-0 bg-charcoal/70 rounded-sm overflow-hidden">
          <div className={appMode === 'catalog' ? 'h-full' : 'hidden'}>
            <CatalogView
              settings={settings}
              onSettingsChange={handleSettingsChange}
              onOpenTagFixer={handleOpenTagFixer}
            />
          </div>

          <div className={appMode === 'tagfix' ? 'h-full' : 'hidden'}>
            <TagFixerView initialFolder={tagFixTarget.folder} initialArtist={tagFixTarget.artist} />
          </div>

          {appMode === 'single' && step === 'source' && (
            <motion.div
              key="step-source"
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              transition={{ duration: 0.4, ease: 'easeOut' }}
              className="h-full overflow-y-auto p-5"
            >
              <section className="shadow-xl h-full my-auto relative">
                <span className="uppercase font-display text-rust font-bold flex items-center mb-2">
                  Add a source
                </span>

                <form onSubmit={handleAnalyze} className="space-y-4 w-full">
                  <div className="flex flex-row items-center justify-between w-full gap-5">
                    <div className="flex flex-1 flex-row items-center border-2 border-rust rounded-sm">
                      <div className="h-full bg-rust p-2 justify-start">
                        <Search className="size-7" />
                      </div>
                      <input
                        type="text"
                        name="sourceInput"
                        value={sourceInput}
                        onChange={e => {
                          setSourceInput(e.target.value);
                          setError(null);
                        }}
                        placeholder="Paste a Spotify/Youtube link or search directly..."
                        className="justify-start flex-1 py-2 px-3 outline-none transition-all"
                        disabled={isAnalyzing || isBatchDownloading}
                      />
                      {sourceInput && (
                        <button
                          type="button"
                          onClick={() => {
                            setSourceInput('');
                            setError(null);
                          }}
                          disabled={isAnalyzing || isBatchDownloading}
                          className="flex justify-end h-full bg-rust/30 hover:rust/90 active:scale-102 p-2 transition-all duration-300 items-center cursor-pointer disabled:opacity-40"
                          title="Clear"
                        >
                          <X className="size-7" />
                        </button>
                      )}
                    </div>

                    <button
                      type="submit"
                      disabled={isAnalyzing || isBatchDownloading || !sourceInput}
                      className="px-5 py-2.5 w-28.75 font-medium bg-olive/60 hover:bg-olive rounded-sm active:scale-98 transition-all duration-300 flex items-center justify-center gap-2 cursor-pointer disabled:opacity-30 disabled:cursor-not-allowed"
                    >
                      {isAnalyzing ? (
                        <RefreshCw className="size-5 animate-spin" />
                      ) : (
                        <>
                          Search
                          <ArrowRight className="w-3.5 h-3.5" />
                        </>
                      )}
                    </button>
                  </div>
                </form>

                {/* Standard Errors Display */}
                <AnimatePresence>
                  {error &&
                    !(
                      error.includes('429') ||
                      error.includes('quota') ||
                      error.includes('Quota') ||
                      error.includes('limit') ||
                      error.includes('EXHAUSTED')
                    ) && (
                      <motion.div
                        initial={{ opacity: 0, y: -8 }}
                        animate={{ opacity: 1, y: 0 }}
                        exit={{ opacity: 0, y: -8 }}
                        id="error-block"
                        className="mt-4 p-4 text-xs flex items-start gap-3"
                      >
                        <AlertCircle className="w-5 h-5 shrink-0 mt-0.5 text-status-failed" />
                        <p className="leading-normal">{error}</p>
                      </motion.div>
                    )}
                </AnimatePresence>

                {/* Analyzing state */}
                <AnimatePresence>
                  {isAnalyzing && (
                    <motion.div
                      initial={{ opacity: 0, y: 12 }}
                      animate={{ opacity: 1, y: 0 }}
                      exit={{ opacity: 0 }}
                      className="mt-6 p-8 text-center flex flex-col items-center justify-center"
                    >
                      <div className="relative mb-5">
                        <div className="w-12 h-12 rounded-full animate-spin" />
                        <Sparkles className="size-10 absolute inset-0 m-auto animate-pulse" />
                      </div>
                      <h3 className="font-display uppercase tracking-[0.25em] mb-2">
                        Analyzing Catalog Metadata
                      </h3>
                      {analyzePercent !== null ? (
                        <div className="w-full max-w-md">
                          <div className="w-full h-2 rounded-sm overflow-hidden bg-olive/30">
                            <motion.div
                              className="bg-gold h-full"
                              initial={{ width: '0%' }}
                              animate={{ width: `${analyzePercent}%` }}
                              transition={{ duration: 0.2 }}
                            />
                          </div>
                        </div>
                      ) : (
                        <p className="h-5 transition-all duration-300">
                          {loadingPhrases[loadingPhraseIndex]}
                        </p>
                      )}
                    </motion.div>
                  )}
                </AnimatePresence>

                <SpotifyPathfinderSettings />
              </section>
            </motion.div>
          )}

          {appMode === 'single' && step === 'configure' && (
            <motion.div
              key="step-configure"
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              exit={{ opacity: 0 }}
              transition={{ duration: 0.4, ease: 'easeOut' }}
              className="h-full overflow-y-auto md:overflow-hidden"
            >
              <div className="grid grid-cols-1 md:grid-cols-2 md:h-full items-start">
                <div className="md:h-full overflow-y-auto">
                  <section className="md:border-b md:border-olive">
                    <span className="font-display uppercase font-bold flex items-center gap-2 px-2.5 py-3 mb-5">
                      <span className="w-1.5 h-1.5" /> Found and ready
                    </span>

                    {isPlaylist ? (
                      <div className="flex items-center gap-4 pl-10">
                        <div className="size-16 shrink-0">
                          {tracks.length > 1 ? (
                            <div className="w-full h-full grid grid-cols-2 grid-rows-2 gap-0.5 rounded">
                              {tracks.slice(0, 4).map(track => (
                                <img
                                  key={track.id}
                                  src={track.coverUrl}
                                  className="w-full h-full object-cover"
                                />
                              ))}
                            </div>
                          ) : (
                            <div className="w-full h-full flex items-center justify-center">
                              <AudioLines className="size-5 text-rust" />
                            </div>
                          )}
                        </div>
                        <span className="font-display text-2xl">{playlistName}</span>
                      </div>
                    ) : (
                      <div className="flex items-center gap-4 pl-10">
                        <img
                          src={tracks[0]?.coverUrl}
                          alt={tracks[0]?.title}
                          referrerPolicy="no-referrer"
                          width={64}
                          height={64}
                          className="w-16 h-16 object-cover shrink-0"
                        />
                        <div className="min-w-0">
                          <p className="text-lg font-semibold truncate">{tracks[0]?.title}</p>
                          <p className="text-[12px] font-display md:text-[14px] mt-0.5 truncate">
                            {tracks[0]?.artist}
                          </p>
                        </div>
                      </div>
                    )}

                    <div className="flex flex-row items-center justify-between px-3 my-6">
                      <button
                        type="button"
                        onClick={goToSource}
                        className="p-2 text-xs md:text-[13px] bg-olive rounded-md uppercase transition-colors cursor-pointer"
                      >
                        ← Back
                      </button>

                      <button
                        type="button"
                        onClick={goToResults}
                        className="flex text-xs md:text-[13px] items-center gap-2.5 p-2 text-rust bg-charcoal hover:ring-2 hover:ring-rust rounded-md uppercase tracking-wide transition-all duration-300 cursor-pointer"
                      >
                        <span>Continue to Download</span>
                        <ArrowRight className="size-5" />
                      </button>
                    </div>
                  </section>
                </div>

                <div
                  className="md:h-full overflow-y-auto md:border-l md:border-olive"
                  style={{ scrollbarWidth: 'thin', scrollbarColor: 'var(--color-gold)' }}
                >
                  <SettingsPanel settings={settings} onChange={handleSettingsChange} />
                </div>
              </div>
            </motion.div>
          )}

          {appMode === 'single' && step === 'results' && (
            <motion.div
              key="step-results"
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              transition={{ duration: 0.4, ease: 'easeOut' }}
              className="h-full"
            >
              <div className="flex flex-col px-2.5 pb-3 h-full overflow-y-auto">
                <div className="flex items-center justify-between my-2.5 px-2 py-1 rounded-sm sticky top-0 z-10 backdrop-blur-xl">
                  <button
                    type="button"
                    onClick={goToConfigure}
                    disabled={isBatchDownloading || isFolderDownloading}
                    className="text-xs bg-olive p-2 scale-98 hover:scale-100 rounded-md uppercase tracking-[0.2em] transition-all duration-300 cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed"
                  >
                    ← Back
                  </button>
                  <button
                    type="button"
                    onClick={goToSource}
                    disabled={isBatchDownloading || isFolderDownloading}
                    className="text-xs p-2 bg-rust scale-98 hover:scale-100 rounded-md uppercase tracking-[0.2em] transition-all duration-300 cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed"
                  >
                    Start over
                  </button>
                </div>

                <motion.section initial={{ opacity: 0 }} animate={{ opacity: 1 }} className="mt-1">
                  <div className="sticky top-9.5 p-2 rounded-sm backdrop-blur-xl z-10">
                    {/* Playlist Batch header */}
                    {isPlaylist && (
                      <div
                        id="batch-actions-header"
                        className="rounded-none flex flex-col md:flex-row md:items-center md:justify-between gap-4"
                      >
                        <div className="text-left md:items-start">
                          <h4 className="text uppercase tracking-[0.3em]">
                            Batch Download Options
                          </h4>
                          <p className="text-[11px] md:text-sm text-rust mt-1">
                            Export all {tracks.length} tracks with embedded ID3 tags, artwork, and
                            your custom naming pattern.
                          </p>
                        </div>

                        <div className="flex flex-row items-start justify-between gap-3">
                          {/* Save directly to folder button */}
                          <button
                            type="button"
                            onClick={handleDownloadToFolder}
                            disabled={isBatchDownloading || isFolderDownloading}
                            className="p-2  border-2 border-gold hover:bg-gold rounded-md text-xs uppercase tracking-[0.15em] transition-colors duration-300 flex items-center justify-center gap-2 cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed disabled:hover:bg-transparent"
                            title="Select a directory on your machine to save all tagged audio files directly into that folder"
                          >
                            {isFolderDownloading ? (
                              <RefreshCw className="size-3 animate-spin" />
                            ) : (
                              <FolderPlus className="size-4 text-cream" />
                            )}
                            <span>Save to Folder</span>
                          </button>

                          {/* Download as ZIP button */}
                          <button
                            type="button"
                            onClick={handleDownloadAll}
                            disabled={isBatchDownloading || isFolderDownloading}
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

                    {/* Folder Download Progress Card */}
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

                    {/* Batch Download Progress Bar */}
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
                        <div className="w-full h-2 bg-charcoal rounded-none overflow-hidden">
                          <motion.div
                            className="bg-rust h-full"
                            initial={{ width: '0%' }}
                            animate={{ width: `${batchProgress}%` }}
                            transition={{ duration: 0.1 }}
                          />
                        </div>
                        <p className="text-[9px] mt-2 uppercase tracking-wide">
                          Tracks are tagged with metadata, covers, and organized inside your
                          archive.
                        </p>
                      </div>
                    )}
                  </div>

                  {/* Track list */}
                  <TrackListHeader trackCount={tracks.length} playlistName={playlistName} />
                  <div ref={containerRef}>
                    <div style={{ height: paddingTop, flexShrink: 0 }} />
                    {virtualItems.map(index => {
                      const track = tracks[index];
                      if (!track) return null;
                      return (
                        <div key={`${track.id}-${index}`} data-index={index} ref={measureElement}>
                          <TrackRow
                            track={track}
                            index={index}
                            onDownloadSingle={handleDownloadSingle}
                            onCancelSingle={handleCancelSingle}
                            onPlayTrack={handlePlayTrack}
                            activeTrackId={playingTrack?.id}
                            isBatchDownloading={isBatchDownloading}
                            isFolderDownloading={isFolderDownloading}
                          />
                        </div>
                      );
                    })}
                    <div style={{ height: paddingBottom, flexShrink: 0 }} />
                  </div>
                </motion.section>
              </div>
            </motion.div>
          )}
        </div>
      </div>

      {/* Immersive Floating Media Workstation Preview Player */}
      <AnimatePresence>
        {playingTrack && <MediaPlayer track={playingTrack} onClose={() => setPlayingTrack(null)} />}
      </AnimatePresence>

      <ReleaseNotesDialog />
    </div>
  );
}
