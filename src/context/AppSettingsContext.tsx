import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type MutableRefObject,
  type ReactNode,
} from 'react';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import type { DownloadSettings } from '../types';
import {
  getSettings,
  pickDownloadFolder,
  setSpeedLimitKbps,
  setTrayBehavior,
  setYoutubeCookies,
  setYoutubeCookiesFromBrowser,
  setYtdlpClients,
  type AppSettings,
} from '../lib/api';

const DEFAULT_DOWNLOAD_SETTINGS: DownloadSettings = {
  format: 'flac',
  bitrate: 'lossless',
  skipMissingTracks: true,
  namingPattern: 'number_artist_title',
  embedId3Tags: true,
  folderNamingPattern: 'album_artist',
};

const COOKIE_SYNC_DEBOUNCE_MS = 400;

interface AppSettingsContextValue {
  /** Persisted backend settings (folder, tray, speed limit, yt-dlp clients, cookies). */
  appSettings: AppSettings | null;
  /** True while the initial backend `get_settings` call is in flight. */
  appSettingsLoading: boolean;
  /** Active download configuration used by link/batch/catalog workflows. */
  settings: DownloadSettings;
  /** Mutable ref always mirroring the latest `settings` without extra effects. */
  settingsRef: MutableRefObject<DownloadSettings>;
  /** Replace download settings and debounce cookie/browser sync to the backend. */
  updateSettings: (next: DownloadSettings) => void;
  /** Open the folder picker and persist the chosen download folder. */
  pickFolder: () => Promise<AppSettings | null>;
  /** Persist global network speed limit (null = unlimited). */
  saveSpeedLimit: (limitKbps: number | null) => Promise<AppSettings>;
  /** Persist tray behavior with optimistic update and rollback on failure. */
  saveTrayBehavior: (patch: { closeToTray?: boolean; minimizeToTray?: boolean }) => Promise<void>;
  /** Persist custom yt-dlp client chain (empty/null = automatic). */
  saveYtdlpClients: (clients: string | null) => Promise<AppSettings>;
}

const AppSettingsContext = createContext<AppSettingsContextValue | null>(null);

export function AppSettingsProvider({ children }: { children: ReactNode }) {
  const [appSettings, setAppSettings] = useState<AppSettings | null>(null);
  const [appSettingsLoading, setAppSettingsLoading] = useState(true);
  const [settings, setSettings] = useState<DownloadSettings>(DEFAULT_DOWNLOAD_SETTINGS);

  const settingsRef = useRef(settings);
  const hydratedRef = useRef(false);
  const cookieTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const browserTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pendingCookiesRef = useRef<string | null | undefined>(undefined);
  const pendingBrowserRef = useRef<string | null | undefined>(undefined);
  const appSettingsRef = useRef<AppSettings | null>(null);

  useEffect(() => {
    let active = true;
    let unlisten: UnlistenFn | undefined;

    const applyPersisted = (next: AppSettings) => {
      appSettingsRef.current = next;
      setAppSettings(next);
    };

    getSettings()
      .then(s => {
        if (!active) return;
        applyPersisted(s);
        setSettings(prev => {
          const next: DownloadSettings = {
            ...prev,
            youtubeCookies:
              pendingCookiesRef.current !== undefined
                ? (pendingCookiesRef.current ?? undefined)
                : (s.youtubeCookies ?? prev.youtubeCookies),
            cookiesFromBrowser:
              pendingBrowserRef.current !== undefined
                ? (pendingBrowserRef.current ?? undefined)
                : (s.cookiesFromBrowser ?? prev.cookiesFromBrowser),
          };
          settingsRef.current = next;
          return next;
        });
      })
      .catch(err => {
        if (active) console.error('[AppSettings] failed to load settings:', err);
      })
      .finally(() => {
        if (!active) return;
        setAppSettingsLoading(false);
        hydratedRef.current = true;

        if (pendingCookiesRef.current !== undefined) {
          const val = pendingCookiesRef.current ?? '';
          pendingCookiesRef.current = undefined;
          setYoutubeCookies(val).catch(err =>
            console.error('[AppSettings] failed to sync YouTube cookies:', err)
          );
        }
        if (pendingBrowserRef.current !== undefined) {
          const val = pendingBrowserRef.current ?? '';
          pendingBrowserRef.current = undefined;
          setYoutubeCookiesFromBrowser(val).catch(err =>
            console.error('[AppSettings] failed to sync cookies-from-browser:', err)
          );
        }
      });

    listen<AppSettings>('settings-updated', event => {
      if (active) applyPersisted(event.payload);
    })
      .then(fn => {
        if (active) unlisten = fn;
        else fn();
      })
      .catch(() => {});

    return () => {
      active = false;
      unlisten?.();
      if (cookieTimerRef.current) clearTimeout(cookieTimerRef.current);
      if (browserTimerRef.current) clearTimeout(browserTimerRef.current);
    };
  }, []);

  const updateSettings = useCallback((next: DownloadSettings) => {
    const prev = settingsRef.current;
    const cookiesChanged = next.youtubeCookies !== prev.youtubeCookies;
    const browserChanged = next.cookiesFromBrowser !== prev.cookiesFromBrowser;
    settingsRef.current = next;
    setSettings(next);

    if (!hydratedRef.current) {
      if (cookiesChanged) pendingCookiesRef.current = next.youtubeCookies ?? null;
      if (browserChanged) pendingBrowserRef.current = next.cookiesFromBrowser ?? null;
      return;
    }

    if (cookiesChanged) {
      if (cookieTimerRef.current) clearTimeout(cookieTimerRef.current);
      cookieTimerRef.current = setTimeout(() => {
        setYoutubeCookies(next.youtubeCookies ?? '').catch(err =>
          console.error('[AppSettings] failed to sync YouTube cookies:', err)
        );
      }, COOKIE_SYNC_DEBOUNCE_MS);
    }

    if (browserChanged) {
      if (browserTimerRef.current) clearTimeout(browserTimerRef.current);
      browserTimerRef.current = setTimeout(() => {
        setYoutubeCookiesFromBrowser(next.cookiesFromBrowser ?? '').catch(err =>
          console.error('[AppSettings] failed to sync cookies-from-browser:', err)
        );
      }, COOKIE_SYNC_DEBOUNCE_MS);
    }
  }, []);

  const pickFolder = useCallback(async () => {
    const result = await pickDownloadFolder();
    if (result) {
      appSettingsRef.current = result;
      setAppSettings(result);
    }
    return result;
  }, []);

  const saveSpeedLimit = useCallback(async (limitKbps: number | null) => {
    const saved = await setSpeedLimitKbps(limitKbps);
    appSettingsRef.current = saved;
    setAppSettings(saved);
    return saved;
  }, []);

  const saveTrayBehavior = useCallback(
    async (patch: { closeToTray?: boolean; minimizeToTray?: boolean }) => {
      const prev = appSettingsRef.current;
      const prevClose = prev?.closeToTray ?? true;
      const prevMin = prev?.minimizeToTray ?? false;
      const nextClose = patch.closeToTray ?? prevClose;
      const nextMin = patch.minimizeToTray ?? prevMin;

      const optimistic: AppSettings = {
        downloadFolder: prev?.downloadFolder ?? null,
        ...prev,
        closeToTray: nextClose,
        minimizeToTray: nextMin,
      };
      appSettingsRef.current = optimistic;
      setAppSettings(optimistic);

      try {
        const saved = await setTrayBehavior({ closeToTray: nextClose, minimizeToTray: nextMin });
        appSettingsRef.current = saved;
        setAppSettings(saved);
      } catch (err) {
        if (prev) {
          appSettingsRef.current = prev;
          setAppSettings(prev);
        }
        throw err;
      }
    },
    []
  );

  const saveYtdlpClients = useCallback(async (clients: string | null) => {
    const saved = await setYtdlpClients(clients);
    appSettingsRef.current = saved;
    setAppSettings(saved);
    return saved;
  }, []);

  const value = useMemo<AppSettingsContextValue>(
    () => ({
      appSettings,
      appSettingsLoading,
      settings,
      settingsRef,
      updateSettings,
      pickFolder,
      saveSpeedLimit,
      saveTrayBehavior,
      saveYtdlpClients,
    }),
    [
      appSettings,
      appSettingsLoading,
      settings,
      updateSettings,
      pickFolder,
      saveSpeedLimit,
      saveTrayBehavior,
      saveYtdlpClients,
    ]
  );

  return <AppSettingsContext.Provider value={value}>{children}</AppSettingsContext.Provider>;
}

export function useAppSettings(): AppSettingsContextValue {
  const ctx = useContext(AppSettingsContext);
  if (!ctx) {
    throw new Error('useAppSettings must be used within an AppSettingsProvider');
  }
  return ctx;
}
