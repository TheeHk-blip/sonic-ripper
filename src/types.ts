export interface Track {
  id: string;
  title: string;
  artist: string;
  album: string;
  year: string;
  trackNumber?: number;
  totalTracks?: number;
  duration: number;
  coverUrl: string;
  previewUrl: string | null;
  status:
    | 'idle'
    | 'scraping'
    | 'downloading'
    | 'transcoding'
    | 'tagging'
    | 'completed'
    | 'failed'
    | 'cancelled';
  progress: number;
  error?: string;
}

export type AudioFormat = 'mp3' | 'flac' | 'm4a' | 'wav' | 'mp4' | 'opus';

export type Bitrate = '128k' | '192k' | '256k' | '320k' | 'lossless';

export interface DownloadSettings {
  format: AudioFormat;
  bitrate: Bitrate;
  concurrency?: number;
  youtubeCookies?: string;
  cookiesFromBrowser?: string;
  sampleRate?: '44100' | '48000';
  videoQuality?: '2160p' | '1440p' | '1080p' | '720p' | '480p' | '360p' | 'best';
  skipMissingTracks?: boolean;
  namingPattern?: 'number_artist_title' | 'number_title' | 'artist_title' | 'title';
  embedId3Tags?: boolean;
  folderNamingPattern?: 'album_artist' | 'year_album' | 'album';
}

export interface NetworkStatus {
  bytesPerSec: number;
  activeDownloads: number;
  limitKbps: number | null;
}

export interface AppErrorPayload {
  error: string;
  code?: string;
}

export function isAppErrorPayload(value: unknown): value is AppErrorPayload {
  return (
    typeof value === 'object' &&
    value !== null &&
    'error' in value &&
    typeof (value as Record<string, unknown>).error === 'string'
  );
}

export function getErrorCode(err: unknown): string | undefined {
  if (isAppErrorPayload(err)) return err.code;
  if (err instanceof Error && 'code' in err) {
    const code = (err as Error & { code?: unknown }).code;
    return typeof code === 'string' ? code : undefined;
  }
  return undefined;
}

export type ExplicitPreference = 'keepAll' | 'skipExplicit' | 'skipClean';

export interface CatalogTrackPreview {
  title: string;
  artist: string;
  videoId?: string | null;
  explicit?: boolean;
}

export interface CatalogItem {
  key: string;
  kind: 'album' | 'ep' | 'single' | string;
  title: string;
  year: string;
  playlistId?: string | null;
  videoId?: string | null;
  coverUrl?: string | null;
  explicit: boolean;
  trackCount: number;
  tracks?: CatalogTrackPreview[];
  status: string;
  diskLocation?: string | null;
  wikiMatched: boolean;
  isDubOrReissue: boolean;
  recommended: boolean;
  error?: string | null;
}

export interface CatalogDiscoverResult {
  artist: string;
  displayArtist: string;
  artistFolder: string;
  channelId?: string | null;
  channelName?: string | null;
  usedCachedIndex: boolean;
  indexWarning?: string | null;
  wikiSummary: string;
  albums: CatalogItem[];
  singles: CatalogItem[];
}

export interface CatalogItemOutcome {
  key: string;
  title: string;
  kind: string;
  status: string;
  location?: string | null;
  error?: string | null;
}

export interface CatalogDownloadResult {
  artist: string;
  artistFolder: string;
  albumsDownloaded: number;
  albumsSkipped: number;
  albumsFailed: number;
  singlesDownloaded: number;
  singlesSkipped: number;
  singlesFailed: number;
  cancelled: boolean;
  outcomes: CatalogItemOutcome[];
}

export interface FixTagJob {
  filePath: string;
  relativePath: string;
  title: string;
  currentArtist: string;
  newArtist: string;
  source: string;
}

export interface FixTagsResult {
  folder: string;
  artistName: string;
  scanned: number;
  updated: number;
  unchanged: number;
  failed: number;
  avoided: boolean;
  avoidedReason?: string | null;
  dryRun: boolean;
  elapsedSecs: number;
  savedSecs: number;
  jobs: FixTagJob[];
  errors: string[];
}
