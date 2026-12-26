import {
  useCallback,
  useDeferredValue,
  useEffect,
  useMemo,
  useRef,
  useState,
  type SubmitEvent,
} from 'react';
import { listen } from '@tauri-apps/api/event';
import type {
  CatalogDiscoverResult,
  CatalogDownloadResult,
  CatalogItem,
  ExplicitPreference,
  Track,
} from '../types';
import {
  analyzeSpotify,
  cancelArtistCatalog,
  discoverArtistCatalog,
  downloadArtistCatalog,
  pickFolder,
} from '../lib/api';
import { useAppSettings } from '../context/AppSettingsContext';
import { friendlyError } from '../lib/errors';

export interface CatalogProgressPayload {
  phase: string;
  completed: number;
  total: number;
  currentKey?: string | null;
  currentTitle: string;
  itemKind?: string | null;
  itemStatus?: string | null;
  message: string;
}

const MISSING_STATUSES = new Set(['pending', 'failed', 'unresolved', 'cancelled']);

export function useCatalog(onPlayTrack: (track: Track) => void) {
  const { settingsRef } = useAppSettings();

  const [artist, setArtist] = useState('');
  const [ytmChannel, setYtmChannel] = useState('');
  const [artistFolder, setArtistFolder] = useState('');
  const [refreshIndex, setRefreshIndex] = useState(false);
  const [showDubsReissues, setShowDubsReissuesState] = useState(false);
  const [explicitPreference, setExplicitPreferenceState] = useState<ExplicitPreference>('keepAll');
  const [filterText, setFilterText] = useState('');
  const deferredFilterText = useDeferredValue(filterText);

  const [isDiscovering, setIsDiscovering] = useState(false);
  const [isDownloading, setIsDownloading] = useState(false);
  const [isCancelling, setIsCancelling] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [progress, setProgress] = useState<CatalogProgressPayload | null>(null);

  const [catalog, setCatalog] = useState<CatalogDiscoverResult | null>(null);
  const [selectedAlbums, setSelectedAlbums] = useState<Set<string>>(() => new Set());
  const [selectedSingles, setSelectedSingles] = useState<Set<string>>(() => new Set());
  const [pinnedAlbums, setPinnedAlbums] = useState<Set<string>>(() => new Set());
  const [pinnedSingles, setPinnedSingles] = useState<Set<string>>(() => new Set());
  const [expandedAlbums, setExpandedAlbums] = useState<Set<string>>(() => new Set());
  const [lastResult, setLastResult] = useState<CatalogDownloadResult | null>(null);

  const [resolvedVideoIds, setResolvedVideoIds] = useState<Record<string, string>>({});
  const [resolvingPreviewKey, setResolvingPreviewKey] = useState<string | null>(null);

  const resolvedVideoIdsRef = useRef(resolvedVideoIds);
  const resolvingPreviewKeyRef = useRef(resolvingPreviewKey);
  const selectedAlbumsRef = useRef(selectedAlbums);
  const selectedSinglesRef = useRef(selectedSingles);
  const catalogArtistRef = useRef('');
  const discoverSeqRef = useRef(0);
  const isMountedRef = useRef(true);

  const catalogArtist = catalog?.displayArtist || catalog?.artist || artist;
  useEffect(() => {
    catalogArtistRef.current = catalogArtist;
  }, [catalogArtist]);

  useEffect(() => {
    selectedAlbumsRef.current = selectedAlbums;
  }, [selectedAlbums]);

  useEffect(() => {
    selectedSinglesRef.current = selectedSingles;
  }, [selectedSingles]);

  useEffect(() => {
    isMountedRef.current = true;
    return () => {
      isMountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    let active = true;
    let rafId: number | null = null;
    let latestProgress: CatalogProgressPayload | null = null;
    const pendingStatuses = new Map<string, { status: string; kind?: string | null }>();

    const flush = () => {
      rafId = null;
      if (!active) return;
      if (latestProgress) {
        setProgress(latestProgress);
        latestProgress = null;
      }
      if (pendingStatuses.size > 0) {
        const updates = new Map(pendingStatuses);
        pendingStatuses.clear();
        setCatalog(prev => {
          if (!prev) return prev;
          const updateList = (items: CatalogItem[]) => {
            let changed = false;
            const next = items.map(item => {
              const upd = updates.get(item.key);
              if (!upd || item.status === upd.status) return item;
              changed = true;
              return { ...item, status: upd.status };
            });
            return changed ? next : items;
          };
          const albums = updateList(prev.albums);
          const singles = updateList(prev.singles);
          if (albums === prev.albums && singles === prev.singles) return prev;
          return { ...prev, albums, singles };
        });
      }
    };

    const unlistenPromise = listen<CatalogProgressPayload>('catalog-progress', event => {
      if (!active) return;
      const payload = event.payload;
      latestProgress = payload;
      if (payload.currentKey && payload.itemStatus) {
        pendingStatuses.set(payload.currentKey, {
          status: payload.itemStatus,
          kind: payload.itemKind,
        });
      }
      if (rafId === null) {
        rafId = requestAnimationFrame(flush);
      }
    }).catch(() => undefined);

    return () => {
      active = false;
      if (rafId !== null) cancelAnimationFrame(rafId);
      unlistenPromise.then(unlisten => unlisten?.());
    };
  }, []);

  const applyDiscovery = useCallback((res: CatalogDiscoverResult) => {
    const recAlbums = new Set(res.albums.filter(a => a.recommended).map(a => a.key));
    const recSingles = new Set(res.singles.filter(s => s.recommended).map(s => s.key));
    selectedAlbumsRef.current = recAlbums;
    selectedSinglesRef.current = recSingles;
    setCatalog(res);
    setArtistFolder(res.artistFolder);
    setExpandedAlbums(new Set());
    setSelectedAlbums(recAlbums);
    setSelectedSingles(recSingles);
    setPinnedAlbums(new Set(recAlbums));
    setPinnedSingles(new Set(recSingles));
  }, []);

  const setShowDubsReissues = useCallback((next: boolean) => {
    if (!next) {
      // Snapshot currently selected dubs/reissues so hiding unchecked ones
      // doesn't re-filter the full list on every subsequent checkbox toggle.
      setPinnedAlbums(new Set(selectedAlbumsRef.current));
      setPinnedSingles(new Set(selectedSinglesRef.current));
    }
    setShowDubsReissuesState(next);
  }, []);

  const handlePickFolder = useCallback(async () => {
    const picked = await pickFolder();
    if (picked && isMountedRef.current) {
      setArtistFolder(picked);
      setCatalog(prev => (prev ? { ...prev, artistFolder: picked } : prev));
    }
  }, []);

  const setExplicitPreference = useCallback(
    async (next: ExplicitPreference) => {
      setExplicitPreferenceState(next);
      if (!catalog || isDownloading) return;
      const seq = ++discoverSeqRef.current;
      setIsDiscovering(true);
      setError(null);
      try {
        const res = await discoverArtistCatalog({
          artist: catalog.artist,
          ytmChannel: ytmChannel.trim() || undefined,
          artistFolder: artistFolder.trim() || catalog.artistFolder,
          refreshIndex: false,
          explicitPreference: next,
        });
        if (isMountedRef.current && discoverSeqRef.current === seq) {
          applyDiscovery(res);
        }
      } catch (err) {
        console.error('[CatalogView] failed to refresh catalog:', err);
        if (isMountedRef.current && discoverSeqRef.current === seq) {
          setError(friendlyError(err, { preserveUnknown: true }));
        }
      } finally {
        if (isMountedRef.current && discoverSeqRef.current === seq) {
          setIsDiscovering(false);
        }
      }
    },
    [applyDiscovery, artistFolder, catalog, isDownloading, ytmChannel]
  );

  const handleDiscover = useCallback(
    async (e: SubmitEvent) => {
      e.preventDefault();
      if (!artist.trim()) {
        setError('Enter an artist name first.');
        return;
      }
      const seq = ++discoverSeqRef.current;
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
          explicitPreference,
        });
        if (isMountedRef.current && discoverSeqRef.current === seq) {
          applyDiscovery(res);
        }
      } catch (err) {
        console.error('[CatalogView] failed to discover catalog:', err);
        if (isMountedRef.current && discoverSeqRef.current === seq) {
          setError(friendlyError(err, { preserveUnknown: true }));
        }
      } finally {
        if (isMountedRef.current && discoverSeqRef.current === seq) {
          setIsDiscovering(false);
        }
      }
    },
    [applyDiscovery, artist, artistFolder, explicitPreference, refreshIndex, ytmChannel]
  );

  const playVideoPreview = useCallback(
    (
      videoId: string,
      title: string,
      trackArtist: string,
      album: string,
      year: string,
      coverUrl?: string | null
    ) => {
      onPlayTrack({
        id: videoId,
        title,
        artist: trackArtist,
        album,
        year,
        trackNumber: 1,
        totalTracks: 1,
        duration: 0,
        coverUrl: coverUrl || `https://i.ytimg.com/vi/${videoId}/hqdefault.jpg`,
        previewUrl: `https://www.youtube.com/watch?v=${videoId}`,
        status: 'idle',
        progress: 0,
      });
    },
    [onPlayTrack]
  );

  const handlePreviewItem = useCallback(
    async (item: CatalogItem, albumName: string) => {
      const existingVid =
        item.videoId ??
        resolvedVideoIdsRef.current[item.key] ??
        item.tracks?.find(t => Boolean(t.videoId))?.videoId ??
        null;
      if (existingVid) {
        playVideoPreview(
          existingVid,
          item.title,
          catalogArtistRef.current,
          albumName,
          item.year,
          item.coverUrl
        );
        return;
      }
      if (!item.playlistId || resolvingPreviewKeyRef.current === item.key) return;
      resolvingPreviewKeyRef.current = item.key;
      setResolvingPreviewKey(item.key);
      try {
        const res = await analyzeSpotify(
          `https://www.youtube.com/playlist?list=${item.playlistId}`
        );
        if (!isMountedRef.current) return;
        const firstTrack = res.type === 'track' ? res.track : res.tracks[0];
        if (firstTrack?.id) {
          resolvedVideoIdsRef.current = {
            ...resolvedVideoIdsRef.current,
            [item.key]: firstTrack.id,
          };
          setResolvedVideoIds(resolvedVideoIdsRef.current);
          playVideoPreview(
            firstTrack.id,
            firstTrack.title || item.title,
            firstTrack.artist || catalogArtistRef.current,
            albumName || firstTrack.album || '',
            item.year || firstTrack.year || '',
            item.coverUrl || firstTrack.coverUrl
          );
        }
      } catch (err) {
        console.error('[CatalogView] failed to resolve preview:', err);
      } finally {
        if (resolvingPreviewKeyRef.current === item.key) {
          resolvingPreviewKeyRef.current = null;
        }
        if (isMountedRef.current) {
          setResolvingPreviewKey(curr => (curr === item.key ? null : curr));
        }
      }
    },
    [playVideoPreview]
  );

  const visibleAlbums = useMemo(() => {
    if (!catalog) return [];
    const q = deferredFilterText.trim().toLowerCase();
    return catalog.albums.filter(item => {
      if (!showDubsReissues && item.isDubOrReissue && !pinnedAlbums.has(item.key)) {
        return false;
      }
      if (q && !item.title.toLowerCase().includes(q) && !item.year.includes(q)) {
        return false;
      }
      return true;
    });
  }, [catalog, showDubsReissues, deferredFilterText, pinnedAlbums]);

  const visibleSingles = useMemo(() => {
    if (!catalog) return [];
    const q = deferredFilterText.trim().toLowerCase();
    return catalog.singles.filter(item => {
      if (!showDubsReissues && item.isDubOrReissue && !pinnedSingles.has(item.key)) {
        return false;
      }
      if (q && !item.title.toLowerCase().includes(q) && !item.year.includes(q)) {
        return false;
      }
      return true;
    });
  }, [catalog, showDubsReissues, deferredFilterText, pinnedSingles]);

  const getAlbumKey = useCallback((idx: number) => visibleAlbums[idx]?.key ?? idx, [visibleAlbums]);

  const toggleItem = useCallback((kind: 'album' | 'single', key: string) => {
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
  }, []);

  const toggleExpandAlbum = useCallback((key: string) => {
    setExpandedAlbums(prev => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  }, []);

  const selectRecommended = useCallback(() => {
    if (!catalog) return;
    const albums = new Set(catalog.albums.filter(a => a.recommended).map(a => a.key));
    const singles = new Set(catalog.singles.filter(s => s.recommended).map(s => s.key));
    setSelectedAlbums(albums);
    setSelectedSingles(singles);
    setPinnedAlbums(new Set(albums));
    setPinnedSingles(new Set(singles));
  }, [catalog]);

  const selectMissing = useCallback(() => {
    if (!catalog) return;
    const isMissing = (item: CatalogItem) => MISSING_STATUSES.has(item.status);
    const albums = new Set(catalog.albums.filter(isMissing).map(a => a.key));
    const singles = new Set(catalog.singles.filter(isMissing).map(s => s.key));
    setSelectedAlbums(albums);
    setSelectedSingles(singles);
    setPinnedAlbums(new Set(albums));
    setPinnedSingles(new Set(singles));
  }, [catalog]);

  const clearSelection = useCallback(() => {
    setSelectedAlbums(new Set());
    setSelectedSingles(new Set());
  }, []);

  const totalSelected = selectedAlbums.size + selectedSingles.size;

  const handleDownloadSelected = useCallback(async () => {
    if (!catalog || totalSelected === 0) return;
    const s = settingsRef.current;
    setIsDownloading(true);
    setIsCancelling(false);
    setError(null);
    setLastResult(null);
    setProgress(null);

    try {
      const result = await downloadArtistCatalog({
        artist: catalog.artist,
        displayArtist: catalog.displayArtist,
        artistFolder: artistFolder.trim() || catalog.artistFolder,
        selectedAlbumKeys: Array.from(selectedAlbums),
        selectedSingleKeys: Array.from(selectedSingles),
        format: s.format,
        bitrate: s.bitrate,
        sampleRate: s.sampleRate,
        videoQuality: s.videoQuality,
        embedId3Tags: s.embedId3Tags !== false,
        concurrency: s.concurrency,
        autoFixYear: true,
        explicitPreference,
      });
      setLastResult(result);

      const refreshed = await discoverArtistCatalog({
        artist: catalog.artist,
        ytmChannel: ytmChannel.trim() || undefined,
        artistFolder: artistFolder.trim() || catalog.artistFolder,
        refreshIndex: false,
        explicitPreference,
      });
      applyDiscovery(refreshed);
    } catch (err) {
      console.error('[CatalogView] failed to download catalog:', err);
      setError(friendlyError(err, { preserveUnknown: true }));
    } finally {
      setIsDownloading(false);
      setIsCancelling(false);
    }
  }, [
    applyDiscovery,
    artistFolder,
    catalog,
    explicitPreference,
    selectedAlbums,
    selectedSingles,
    settingsRef,
    totalSelected,
    ytmChannel,
  ]);

  const handleCancel = useCallback(async () => {
    setIsCancelling(true);
    try {
      await cancelArtistCatalog();
    } catch {
      setIsCancelling(false);
    }
  }, []);

  const progressPercent =
    progress && progress.total > 0
      ? Math.min(100, Math.round((progress.completed / progress.total) * 100))
      : 0;

  return {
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
  };
}
