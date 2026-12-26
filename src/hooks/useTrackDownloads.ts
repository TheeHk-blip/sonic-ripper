import { useCallback, useEffect, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { cancelBatch, cancelDownload, downloadBatch, downloadTrack } from '../lib/api';
import { friendlyError } from '../lib/errors';
import { useAppSettings } from '../context/AppSettingsContext';
import { getErrorCode, type Track } from '../types';

type TrackProgressEvent = {
  trackId: string;
  phase: 'downloading' | 'transcoding' | 'tagging';
  percent: number;
  stream: 'video' | 'audio';
};

type DoneEvent = {
  trackId: string;
  ok: boolean;
  cancelled?: boolean;
  error?: string;
  code?: string;
};

type PendingPatch = {
  status: Track['status'];
  progress: number;
  error?: string;
};

const FLUSH_INTERVAL_MS = 100;

interface UseTrackDownloadsOptions {
  initialTracks: Track[];
  playlistName: string;
  isAlbum: boolean;
  onError: (msg: string | null) => void;
}

export function useTrackDownloads({
  initialTracks,
  playlistName,
  isAlbum,
  onError,
}: UseTrackDownloadsOptions) {
  const { appSettings, settingsRef, pickFolder } = useAppSettings();
  const [tracks, setTracks] = useState<Track[]>(initialTracks);
  const [isBatchDownloading, setIsBatchDownloading] = useState(false);
  const [isFolderDownloading, setIsFolderDownloading] = useState(false);
  const [folderProgressText, setFolderProgressText] = useState('');
  const [isCancellingBatch, setIsCancellingBatch] = useState(false);

  const pendingProgressRef = useRef(new Map<string, TrackProgressEvent>());
  const pendingPatchesRef = useRef(new Map<string, PendingPatch>());
  const pendingFolderTextRef = useRef<string | null>(null);
  const flushTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const folderFinishTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const folderCancelRequestedRef = useRef(false);
  const activeRef = useRef(true);

  const flushUpdates = useCallback(() => {
    flushTimerRef.current = null;
    if (!activeRef.current) return;

    const progressSnapshot =
      pendingProgressRef.current.size > 0 ? new Map(pendingProgressRef.current) : null;
    const patchSnapshot =
      pendingPatchesRef.current.size > 0 ? new Map(pendingPatchesRef.current) : null;
    const nextFolderText = pendingFolderTextRef.current;

    pendingProgressRef.current.clear();
    pendingPatchesRef.current.clear();
    pendingFolderTextRef.current = null;

    if (progressSnapshot || patchSnapshot) {
      setTracks(prev => {
        let changed = false;
        const next = prev.map(t => {
          const patch = patchSnapshot?.get(t.id);
          if (patch) {
            if (
              t.status === patch.status &&
              t.progress === patch.progress &&
              t.error === patch.error
            ) {
              return t;
            }
            changed = true;
            return { ...t, status: patch.status, progress: patch.progress, error: patch.error };
          }

          const upd = progressSnapshot?.get(t.id);
          if (!upd) return t;
          if (t.status === 'completed' || t.status === 'failed' || t.status === 'cancelled') {
            return t;
          }
          if (t.status === upd.phase && t.progress === upd.percent) return t;
          changed = true;
          return { ...t, status: upd.phase, progress: upd.percent };
        });
        return changed ? next : prev;
      });
    }

    if (nextFolderText !== null) {
      setFolderProgressText(nextFolderText);
    }
  }, []);

  const scheduleFlush = useCallback(() => {
    if (flushTimerRef.current === null) {
      flushTimerRef.current = setTimeout(flushUpdates, FLUSH_INTERVAL_MS);
    }
  }, [flushUpdates]);

  const queuePatch = useCallback(
    (trackId: string, patch: PendingPatch) => {
      pendingProgressRef.current.delete(trackId);
      pendingPatchesRef.current.set(trackId, patch);
      scheduleFlush();
    },
    [scheduleFlush]
  );

  useEffect(() => {
    activeRef.current = true;

    const unlistenProgressPromise = listen<TrackProgressEvent>('track-progress', event => {
      if (!activeRef.current) return;
      pendingProgressRef.current.set(event.payload.trackId, event.payload);
      scheduleFlush();
    }).catch(err => {
      console.error('[track-progress] failed to subscribe to progress events:', err);
      return undefined;
    });

    const unlistenDonePromise = listen<DoneEvent>('track-done', event => {
      if (!activeRef.current) return;
      const { trackId, ok, cancelled, error, code } = event.payload;
      pendingProgressRef.current.delete(trackId);
      pendingPatchesRef.current.delete(trackId);
      setTracks(prev => {
        let changed = false;
        const next = prev.map(t => {
          if (t.id !== trackId) return t;
          const nextStatus: Track['status'] = ok ? 'completed' : cancelled ? 'cancelled' : 'failed';
          const nextProgress = ok ? 100 : 0;
          const nextError =
            ok || cancelled
              ? undefined
              : error
                ? friendlyError({ error, code })
                : (t.error ?? 'Failed to process track.');
          if (t.status === nextStatus && t.progress === nextProgress && t.error === nextError) {
            return t;
          }
          changed = true;
          return { ...t, status: nextStatus, progress: nextProgress, error: nextError };
        });
        return changed ? next : prev;
      });
    }).catch(err => {
      console.error('[track-done] failed to subscribe to done events:', err);
      return undefined;
    });

    return () => {
      activeRef.current = false;
      if (flushTimerRef.current !== null) clearTimeout(flushTimerRef.current);
      if (folderFinishTimerRef.current !== null) clearTimeout(folderFinishTimerRef.current);
      unlistenProgressPromise.then(unlisten => unlisten?.());
      unlistenDonePromise.then(unlisten => unlisten?.());
    };
  }, [scheduleFlush]);

  const handleDownloadSingle = useCallback(
    async (trackToDownload: Track) => {
      const s = settingsRef.current;
      pendingProgressRef.current.delete(trackToDownload.id);
      pendingPatchesRef.current.delete(trackToDownload.id);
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
              ? {
                  ...t,
                  status: 'failed',
                  progress: 0,
                  error: message || 'Failed to process track.',
                }
              : t
          )
        );
      }
    },
    [settingsRef]
  );

  const handleCancelSingle = useCallback(async (track: Track) => {
    try {
      await cancelDownload(track.id);
    } catch (err) {
      console.error(`Failed to cancel "${track.title}":`, err);
    }
  }, []);

  const handleDownloadAll = useCallback(async () => {
    if (tracks.length === 0) return;

    const s = settingsRef.current;
    pendingProgressRef.current.clear();
    pendingPatchesRef.current.clear();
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
        format: s.format,
        bitrate: s.bitrate,
        playlistName,
        sampleRate: s.sampleRate,
        videoQuality: s.videoQuality,
        skipMissingTracks: s.skipMissingTracks,
        namingPattern: s.namingPattern || 'artist_title',
        embedId3Tags: s.embedId3Tags !== false,
        folderNamingPattern: isAlbum ? s.folderNamingPattern || 'album_artist' : undefined,
        isAlbum,
        concurrency: s.concurrency,
      });

      setTracks(prev =>
        prev.map(t => {
          if (t.status === 'completed' || t.status === 'failed' || t.status === 'cancelled') {
            return t;
          }
          if (!t.previewUrl) {
            return {
              ...t,
              status: 'failed',
              progress: 0,
              error: "Couldn't find a YouTube match for this track.",
            };
          }
          return { ...t, status: 'completed', progress: 100 };
        })
      );
    } catch (err) {
      console.error('Batch download failed:', err);
      if (getErrorCode(err) === 'CANCELLED') {
        setTracks(prev =>
          prev.map(t =>
            t.status === 'completed'
              ? t
              : { ...t, status: 'cancelled', progress: 0, error: undefined }
          )
        );
      } else {
        const message = friendlyError(err);
        onError(`Batch download failed: ${message}`);
        setTracks(prev =>
          prev.map(t =>
            t.status === 'completed'
              ? t
              : { ...t, status: 'failed', progress: 0, error: t.error ?? message }
          )
        );
      }
    } finally {
      setIsBatchDownloading(false);
      setIsCancellingBatch(false);
    }
  }, [isAlbum, onError, playlistName, settingsRef, tracks]);

  const handleCancelBatch = useCallback(async () => {
    folderCancelRequestedRef.current = true;
    setIsCancellingBatch(true);
    try {
      await cancelBatch(tracks.map(t => t.id));
    } catch (err) {
      console.error('Failed to cancel batch download:', err);
      setIsCancellingBatch(false);
    }
  }, [tracks]);

  const downloadFolder = appSettings?.downloadFolder;

  const handleDownloadToFolder = useCallback(async () => {
    if (tracks.length === 0) return;
    if (folderFinishTimerRef.current) {
      clearTimeout(folderFinishTimerRef.current);
      folderFinishTimerRef.current = null;
    }

    try {
      if (!downloadFolder) {
        const picked = await pickFolder();
        if (!picked || !picked.downloadFolder) return;
      }
    } catch (err) {
      onError('Could not read download settings: ' + (friendlyError(err) || 'unknown error.'));
      return;
    }

    folderCancelRequestedRef.current = false;
    setIsFolderDownloading(true);
    onError(null);

    const tracksSnapshot = tracks;
    const settingsSnapshot = settingsRef.current;
    const total = tracksSnapshot.length;
    let completedCount = 0;

    const collectionName =
      playlistName ||
      tracksSnapshot[0]?.album ||
      tracksSnapshot[0]?.year ||
      (tracksSnapshot[0]?.artist ? `${tracksSnapshot[0].artist} - Album` : 'Unknown Album');
    const concurrency = settingsSnapshot.concurrency ?? 6;

    let nextIndex = 0;
    let stopRequested = false;

    const runNext = async (): Promise<void> => {
      while (!stopRequested && !folderCancelRequestedRef.current) {
        const i = nextIndex++;
        if (i >= total) return;

        const track = tracksSnapshot[i];
        queuePatch(track.id, { status: 'scraping', progress: 0 });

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
            isAlbum,
            workerShare: Math.min(concurrency, total),
          });

          completedCount++;
          queuePatch(track.id, { status: 'completed', progress: 100 });
        } catch (err) {
          console.error(`Folder download error on track ${track.title}:`, err);
          if (getErrorCode(err) === 'CANCELLED') {
            queuePatch(track.id, { status: 'cancelled', progress: 0 });
            stopRequested = true;
            return;
          }
          const message = friendlyError(err);
          queuePatch(track.id, { status: 'failed', progress: 0, error: message });
          if (!settingsSnapshot.skipMissingTracks) {
            stopRequested = true;
            onError(`Folder download stopped: ${message}`);
            return;
          }
        }

        pendingFolderTextRef.current = `Downloaded ${completedCount}/${total} tracks…`;
        scheduleFlush();
      }
    };

    const workerCount = Math.min(concurrency, total);
    await Promise.all(Array.from({ length: workerCount }, runNext));

    if (flushTimerRef.current !== null) {
      clearTimeout(flushTimerRef.current);
    }
    flushUpdates();

    setIsCancellingBatch(false);
    setFolderProgressText(
      folderCancelRequestedRef.current
        ? `Cancelled after saving ${completedCount} of ${total} tracks.`
        : `Saved ${completedCount} of ${total} tracks to your configured download folder.`
    );
    folderFinishTimerRef.current = setTimeout(() => {
      folderFinishTimerRef.current = null;
      setIsFolderDownloading(false);
      setFolderProgressText('');
    }, 3000);
  }, [
    downloadFolder,
    flushUpdates,
    isAlbum,
    onError,
    pickFolder,
    playlistName,
    queuePatch,
    scheduleFlush,
    settingsRef,
    tracks,
  ]);

  return {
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
  };
}
