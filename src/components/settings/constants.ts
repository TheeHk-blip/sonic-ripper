import type { AudioFormat, Bitrate, DownloadSettings } from '../../types';

export const MIN_CONCURRENCY = 1;
export const MAX_CONCURRENCY = 16;
export const DEFAULT_CONCURRENCY = 6;

// yt-dlp client chain (Advanced section). Mirrors the backend's validation so
// mistakes are caught before saving; the backend re-validates anyway.
const MAX_CLIENT_ENTRIES = 6;
const MAX_CLIENTS_LEN = 200;
const CLIENT_ENTRY = /^[A-Za-z0-9_,+-]+$/;

export function validateClientChain(raw: string): string | null {
  if (raw.length > MAX_CLIENTS_LEN) return `Too long (max ${MAX_CLIENTS_LEN} characters).`;
  const entries = raw
    .split(';')
    .map(e => e.trim())
    .filter(Boolean);
  if (entries.length > MAX_CLIENT_ENTRIES) return `Too many attempts (max ${MAX_CLIENT_ENTRIES}).`;
  const bad = entries.find(e => e.toLowerCase() !== 'default' && !CLIENT_ENTRY.test(e));
  return bad ? `Invalid client "${bad}": use only letters, digits and _ , - +` : null;
}

export const CLIENT_PRESETS: { value: string; label: string; desc: string }[] = [
  {
    value: '',
    label: 'Automatic (recommended)',
    desc: "Tries yt-dlp's own choice first, then built-in fallbacks if YouTube rejects it.",
  },
  {
    value: 'default',
    label: 'yt-dlp defaults only',
    desc: 'Never override the client. No fallbacks, so failures surface faster.',
  },
];

export const FORMATS: { value: AudioFormat; label: string; ext: string }[] = [
  { value: 'flac', label: 'FLAC (Lossless)', ext: '.flac' },
  { value: 'mp3', label: 'MP3 (Standard)', ext: '.mp3' },
  { value: 'm4a', label: 'M4A (AAC Audio)', ext: '.m4a' },
  { value: 'opus', label: 'Opus (Efficient)', ext: '.opus' },
  { value: 'wav', label: 'WAV (Waveform)', ext: '.wav' },
  { value: 'mp4', label: 'MP4 Video', ext: '.mp4' },
];

export const LOSSY_BITRATES: { value: Bitrate; label: string; desc: string }[] = [
  { value: '128k', label: '128 Kbps', desc: 'Basic quality, smaller file' },
  { value: '192k', label: '192 Kbps', desc: 'Standard quality, smaller file' },
  { value: '256k', label: '256 Kbps', desc: 'High quality, balanced file size' },
  { value: '320k', label: '320 Kbps', desc: 'Extreme quality, best for MP3/M4A' },
];

export const VIDEO_QUALITIES: {
  value: NonNullable<DownloadSettings['videoQuality']>;
  label: string;
  desc: string;
}[] = [
  {
    value: 'best',
    label: 'Max Resolution',
    desc: 'Highest available video feed with premium audio',
  },
  {
    value: '2160p',
    label: 'Ultra HD (4K / 2160p)',
    desc: '3840x2160 resolution ultra high-definition video stream',
  },
  {
    value: '1440p',
    label: 'Quad HD (2K / 1440p)',
    desc: '2560x1440 resolution enhanced high-definition video stream',
  },
  {
    value: '1080p',
    label: 'Full HD (1080p)',
    desc: '1920x1080 resolution high-definition video stream',
  },
  { value: '720p', label: 'Standard HD (720p)', desc: '1280x720 standard HD video stream' },
  {
    value: '480p',
    label: 'Standard Quality (480p)',
    desc: '854x480 standard definition video stream',
  },
];

export const SAMPLE_RATES: { value: '44100' | '48000'; label: string; desc: string }[] = [
  { value: '44100', label: '44.1 kHz', desc: 'CD Quality' },
  { value: '48000', label: '48.0 kHz', desc: 'Studio Quality' },
];

export const FILE_NAMING_PATTERNS: {
  id: NonNullable<DownloadSettings['namingPattern']>;
  label: string;
  example: string;
}[] = [
  {
    id: 'artist_title',
    label: 'Artist - Title',
    example: 'Daft Punk - One More Time.mp3',
  },
  {
    id: 'number_artist_title',
    label: '01 - Artist - Title',
    example: '01 - Daft Punk - One More Time.mp3',
  },
  {
    id: 'number_title',
    label: '01 - Title',
    example: '01 - One More Time.mp3',
  },
  { id: 'title', label: 'Title Only', example: 'One More Time.mp3' },
];

export const FOLDER_NAMING_PATTERNS: {
  id: NonNullable<DownloadSettings['folderNamingPattern']>;
  label: string;
  example: string;
}[] = [
  {
    id: 'album_artist',
    label: 'Album - Artist',
    example: 'Discovery - Daft Punk',
  },
  {
    id: 'year_album',
    label: 'Year - Album',
    example: '2001 - Discovery',
  },
  { id: 'album', label: 'Album Only', example: 'Discovery' },
];
