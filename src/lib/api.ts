import { invoke } from '@tauri-apps/api/core';
import { open } from '@tauri-apps/plugin-dialog';
import {
  Track,
  CatalogDiscoverResult,
  CatalogDownloadResult,
  FixTagsResult,
  NetworkStatus,
} from '../types';

export interface ApiError {
  error: string;
  code?: string;
}

function toError(err: unknown): Error & { code?: string } {
  if (err && typeof err === 'object' && 'error' in err) {
    const apiErr = err as ApiError;
    const e = new Error(apiErr.error) as Error & { code?: string };
    Object.defineProperty(e, 'code', {
      value: apiErr.code,
      enumerable: true,
      writable: true,
      configurable: true,
    });
    return e;
  }
  return new Error(typeof err === 'string' ? err : 'Unknown error.');
}

export type AnalyzeResponse =
  | { type: 'track'; track: Track }
  | { type: 'playlist'; playlistName: string; isAlbum: boolean; tracks: Track[] };

export async function analyzeSpotify(url: string): Promise<AnalyzeResponse> {
  try {
    return await invoke<AnalyzeResponse>('analyze', { url });
  } catch (err) {
    throw toError(err);
  }
}

export interface AppSettings {
  downloadFolder: string | null;
  youtubeCookies?: string | null;
  cookiesFromBrowser?: string | null;
  ytdlpClients?: string | null;
  speedLimitKbps?: number | null;
  closeToTray?: boolean | null;
  minimizeToTray?: boolean | null;
}

export async function getSettings(): Promise<AppSettings> {
  try {
    return await invoke<AppSettings>('get_settings');
  } catch (err) {
    throw toError(err);
  }
}

export async function setDownloadFolder(folder: string): Promise<AppSettings> {
  try {
    return await invoke<AppSettings>('set_download_folder', { folder });
  } catch (err) {
    throw toError(err);
  }
}

export async function pickDownloadFolder(): Promise<AppSettings | null> {
  const selected = await open({ directory: true, multiple: false });
  if (!selected || Array.isArray(selected)) return null;
  return setDownloadFolder(selected);
}

export interface DownloadOptions {
  format: string;
  bitrate: string;
  youtubeCookies?: string;
  cookiesFromBrowser?: string;
  sampleRate?: string;
  videoQuality?: string;
  ytdlpClients?: string;
  namingPattern: string;
  embedId3Tags: boolean;
  albumFolder?: string;
  albumName?: string;
  folderNamingPattern?: string;
  isAlbum?: boolean;
  workerShare?: number;
}

export async function downloadTrack(track: Track, opts: DownloadOptions): Promise<string> {
  try {
    return await invoke<string>('download_track', { track, opts });
  } catch (err) {
    throw toError(err);
  }
}

export interface DownloadBatchOptions extends DownloadOptions {
  playlistName: string;
  saveInFolder?: boolean;
  skipMissingTracks?: boolean;
  isAlbum: boolean;
  concurrency?: number;
}

export async function downloadBatch(tracks: Track[], opts: DownloadBatchOptions): Promise<string> {
  try {
    return await invoke<string>('download_batch', { tracks, args: opts });
  } catch (err) {
    throw toError(err);
  }
}

export async function startPreview(
  url: string,
  kind: 'video',
  opts?: {
    youtubeCookies?: string;
    cookiesFromBrowser?: string;
  }
): Promise<string> {
  try {
    return await invoke<string>('start_preview', {
      url,
      kind,
      youtubeCookies: opts?.youtubeCookies ?? null,
      cookiesFromBrowser: opts?.cookiesFromBrowser ?? null,
    });
  } catch (err) {
    throw toError(err);
  }
}

export async function stopPreview(): Promise<void> {
  try {
    await invoke('stop_preview');
  } catch (err) {
    throw toError(err);
  }
}

export async function cancelDownload(trackId: string): Promise<boolean> {
  try {
    return await invoke<boolean>('cancel_download', { trackId });
  } catch (err) {
    throw toError(err);
  }
}

export async function cancelBatch(trackIds: string[]): Promise<number> {
  try {
    return await invoke<number>('cancel_batch', { trackIds });
  } catch (err) {
    throw toError(err);
  }
}

export async function setYtdlpClients(clients?: string | null): Promise<AppSettings> {
  try {
    return await invoke<AppSettings>('set_ytdlp_clients', { clients: clients?.trim() || null });
  } catch (err) {
    throw toError(err);
  }
}

export async function setYoutubeCookies(cookies?: string | null) {
  try {
    return await invoke<AppSettings>('set_youtube_cookies', { cookies: cookies ?? null });
  } catch (err) {
    throw toError(err);
  }
}

export async function setYoutubeCookiesFromBrowser(browser?: string | null) {
  try {
    return await invoke<AppSettings>('set_cookies_from_browser', { browser: browser ?? null });
  } catch (err) {
    throw toError(err);
  }
}

export async function pickFolder(): Promise<string | null> {
  const selected = await open({ directory: true, multiple: false });
  if (!selected || Array.isArray(selected)) return null;
  return selected;
}

export interface CatalogDiscoverRequest {
  artist: string;
  ytmChannel?: string;
  artistFolder?: string;
  refreshIndex?: boolean;
  indexAgeDays?: number;
}

export async function discoverArtistCatalog(
  req: CatalogDiscoverRequest
): Promise<CatalogDiscoverResult> {
  try {
    return await invoke<CatalogDiscoverResult>('discover_artist_catalog', { req });
  } catch (err) {
    throw toError(err);
  }
}

export interface CatalogDownloadRequest {
  artist: string;
  displayArtist?: string;
  artistFolder: string;
  selectedAlbumKeys: string[];
  selectedSingleKeys: string[];
  format: string;
  bitrate: string;
  sampleRate?: string;
  videoQuality?: string;
  embedId3Tags?: boolean;
  concurrency?: number;
  autoFixYear?: boolean;
}

export async function downloadArtistCatalog(
  req: CatalogDownloadRequest
): Promise<CatalogDownloadResult> {
  try {
    return await invoke<CatalogDownloadResult>('download_artist_catalog', { req });
  } catch (err) {
    throw toError(err);
  }
}

export async function cancelArtistCatalog(): Promise<boolean> {
  try {
    return await invoke<boolean>('cancel_artist_catalog');
  } catch (err) {
    throw toError(err);
  }
}

export interface FixTagsRequest {
  folder: string;
  artistName?: string;
  dryRun?: boolean;
  offline?: boolean;
  refreshIndex?: boolean;
  strict?: boolean;
  forceYtm?: boolean;
  workers?: number;
}

export async function fixArtistFolder(req: FixTagsRequest): Promise<FixTagsResult> {
  try {
    return await invoke<FixTagsResult>('fix_artist_folder', { req });
  } catch (err) {
    throw toError(err);
  }
}

export async function getNetworkStatus(): Promise<NetworkStatus> {
  try {
    return await invoke<NetworkStatus>('get_network_status');
  } catch (err) {
    throw toError(err);
  }
}

export async function setSpeedLimitKbps(limitKbps: number | null): Promise<AppSettings> {
  try {
    return await invoke<AppSettings>('set_speed_limit_kbps', { limitKbps });
  } catch (err) {
    throw toError(err);
  }
}

export async function setTrayBehavior(opts: {
  closeToTray?: boolean;
  minimizeToTray?: boolean;
}): Promise<AppSettings> {
  try {
    return await invoke<AppSettings>('set_tray_behavior', {
      closeToTray: opts.closeToTray ?? null,
      minimizeToTray: opts.minimizeToTray ?? null,
    });
  } catch (err) {
    throw toError(err);
  }
}

export async function hideToTray(): Promise<void> {
  try {
    await invoke('hide_to_tray');
  } catch (err) {
    throw toError(err);
  }
}

export async function showFromTray(): Promise<void> {
  try {
    await invoke('show_from_tray');
  } catch (err) {
    throw toError(err);
  }
}
