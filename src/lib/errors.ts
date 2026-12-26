import { getErrorCode, isAppErrorPayload } from '../types';

export interface FriendlyErrorOptions {
  preserveUnknown?: boolean;
}

export function friendlyError(err: unknown, options?: FriendlyErrorOptions): string {
  const code = getErrorCode(err);
  const raw = isAppErrorPayload(err)
    ? err.error
    : err instanceof Error
      ? err.message
      : String(err ?? '');
  const lower = raw.toLowerCase();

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
  if (
    lower.includes('dns error') ||
    lower.includes('failed to lookup address') ||
    lower.includes('temporary failure in name resolution') ||
    lower.includes('name or service not known') ||
    lower.includes('no such host')
  ) {
    return "Couldn't reach the server — check your internet connection or DNS settings and try again.";
  }
  if (
    raw.includes('Network error') ||
    lower.includes('error sending request for url') ||
    lower.includes('error trying to connect') ||
    lower.includes('connection refused') ||
    lower.includes('connection reset') ||
    lower.includes('network is unreachable') ||
    lower.includes('timed out')
  ) {
    return 'Network error — check your connection and try again.';
  }
  const ytmHttpMatch = raw.match(/YTM\s+\w+:\s*HTTP\s+(\d{3})/i);
  if (ytmHttpMatch) {
    const status = Number(ytmHttpMatch[1]);
    if (status === 429) {
      return 'Too many requests to YouTube Music. Wait a moment and try again.';
    }
    if (status === 401 || status === 403) {
      return 'YouTube Music rejected the request. Refresh your cookies in Settings and try again.';
    }
    if (status >= 500) {
      return 'YouTube Music is temporarily unavailable. Try again in a moment.';
    }
    return `YouTube Music returned an error (HTTP ${status}). Try again later.`;
  }
  if (/YTM\s+\w+\s+JSON error/i.test(raw)) {
    return 'Received an unexpected response from YouTube Music. Try again later.';
  }
  if (lower.includes('ffmpeg')) {
    return 'Something went wrong converting or tagging this file.';
  }
  if (lower.includes('yt-dlp')) {
    return 'The downloader ran into an unexpected error fetching this track. Try again later';
  }
  if (options?.preserveUnknown && raw.trim()) {
    return raw;
  }
  return 'Something wrong happened. Try again';
}
