import { useCallback, useEffect, useMemo, useState, type FormEvent } from 'react';
import { listen } from '@tauri-apps/api/event';
import { analyzeSpotify } from '../lib/api';
import { friendlyError } from '../lib/errors';
import type { Track } from '../types';

export const LOADING_PHRASES = [
  'Querying official registry database...',
  'Matching stream frequencies with metadata...',
  'Syncing high-fidelity 600x600px album art...',
  'Injecting catalog tagging descriptors...',
  'Finalizing raw audio buffers...',
  'Hang tight, large playlists take a while!',
] as const;

export interface AnalysisResult {
  tracks: Track[];
  playlistName: string;
  isAlbum: boolean;
  isPlaylist: boolean;
}

export function useAnalyzeSource(onAnalyzed: (result: AnalysisResult) => void) {
  const [sourceInput, setSourceInput] = useState('');
  const [isAnalyzing, setIsAnalyzing] = useState(false);
  const [analyzeProgress, setAnalyzeProgress] = useState<{
    completed: number;
    total: number;
  } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loadingPhraseIndex, setLoadingPhraseIndex] = useState(0);

  const analyzePercent = useMemo(() => {
    if (!analyzeProgress || analyzeProgress.total <= 1) return null;
    return Math.min(100, Math.round((analyzeProgress.completed / analyzeProgress.total) * 100));
  }, [analyzeProgress]);

  useEffect(() => {
    let active = true;
    let rafId: number | null = null;
    let latest: { completed: number; total: number } | null = null;

    const flush = () => {
      rafId = null;
      if (!active || !latest) return;
      setAnalyzeProgress(latest);
      latest = null;
    };

    const unlistenPromise = listen<{ completed: number; total: number }>(
      'analyze-progress',
      event => {
        if (!active) return;
        latest = event.payload;
        if (rafId === null) {
          rafId = requestAnimationFrame(flush);
        }
      }
    ).catch(err => {
      console.error('[analyze-progress] failed to subscribe to progress events:', err);
      return undefined;
    });

    return () => {
      active = false;
      if (rafId !== null) cancelAnimationFrame(rafId);
      unlistenPromise.then(unlisten => unlisten?.());
    };
  }, []);

  useEffect(() => {
    if (!isAnalyzing) return;
    const interval = setInterval(() => {
      setLoadingPhraseIndex(prev => (prev + 1) % LOADING_PHRASES.length);
    }, 2500);
    return () => clearInterval(interval);
  }, [isAnalyzing]);

  const clearError = useCallback(() => setError(null), []);

  const handleAnalyze = useCallback(
    async (e: FormEvent) => {
      e.preventDefault();
      if (!sourceInput) {
        setError('Please paste a link or enter song search terms first.');
        return;
      }

      setIsAnalyzing(true);
      setError(null);
      setAnalyzeProgress(null);

      try {
        const data = await analyzeSpotify(sourceInput);

        if (data.type === 'playlist') {
          onAnalyzed({
            isPlaylist: true,
            playlistName: data.playlistName,
            isAlbum: data.isAlbum,
            tracks: data.tracks.map(t => ({
              ...t,
              status: 'idle',
              progress: 0,
            })),
          });
        } else {
          onAnalyzed({
            isPlaylist: false,
            playlistName: '',
            isAlbum: false,
            tracks: [
              {
                ...data.track,
                status: 'idle',
                progress: 0,
              },
            ],
          });
        }
      } catch (err) {
        console.error(err);
        setError(
          friendlyError(err) || 'Something went wrong. Please check your link and try again.'
        );
      } finally {
        setIsAnalyzing(false);
      }
    },
    [onAnalyzed, sourceInput]
  );

  return {
    sourceInput,
    setSourceInput,
    isAnalyzing,
    analyzePercent,
    loadingPhrase: LOADING_PHRASES[loadingPhraseIndex],
    error,
    setError,
    clearError,
    handleAnalyze,
  };
}
