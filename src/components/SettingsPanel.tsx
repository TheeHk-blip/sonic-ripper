import { useEffect, useState } from 'react';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { DownloadSettings, AudioFormat, Bitrate } from '../types';
import { Settings, FileAudio, Disc, FileVideo, FolderOpen, RefreshCw } from 'lucide-react';
import {
  getSettings,
  pickDownloadFolder,
  setSpeedLimitKbps,
  setTrayBehavior,
  setYtdlpClients,
  type AppSettings,
} from '../lib/api';
import {
  formatSpeedLimitKbps,
  MAX_SPEED_LIMIT_KBPS,
  MIN_SPEED_LIMIT_KBPS,
  parseCustomSpeedLimitKbps,
  SPEED_LIMIT_PRESETS,
} from '../lib/network';

interface SettingsPanelProps {
  settings: DownloadSettings;
  onChange: (settings: DownloadSettings) => void;
}

const MIN_CONCURRENCY = 1;
const MAX_CONCURRENCY = 16;
const DEFAULT_CONCURRENCY = 6;

// yt-dlp client chain (Advanced section). Mirrors the backend's validation so
// mistakes are caught before saving; the backend re-validates anyway.
const MAX_CLIENT_ENTRIES = 6;
const MAX_CLIENTS_LEN = 200;
const CLIENT_ENTRY = /^[A-Za-z0-9_,+-]+$/;

function validateClientChain(raw: string): string | null {
  if (raw.length > MAX_CLIENTS_LEN) return `Too long (max ${MAX_CLIENTS_LEN} characters).`;
  const entries = raw
    .split(';')
    .map(e => e.trim())
    .filter(Boolean);
  if (entries.length > MAX_CLIENT_ENTRIES) return `Too many attempts (max ${MAX_CLIENT_ENTRIES}).`;
  const bad = entries.find(e => e.toLowerCase() !== 'default' && !CLIENT_ENTRY.test(e));
  return bad ? `Invalid client "${bad}": use only letters, digits and _ , - +` : null;
}

const CLIENT_PRESETS: { value: string; label: string; desc: string }[] = [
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

export default function SettingsPanel({ settings, onChange }: SettingsPanelProps) {
  const [downloadFolder, setDownloadFolder] = useState<string | null>(null);
  const [folderLoading, setFolderLoading] = useState(true);
  const [folderPicking, setFolderPicking] = useState(false);
  const [isEditingCookies, setIsEditingCookies] = useState(false);
  const [clientSpec, setClientSpec] = useState(''); // saved value ('' = automatic)
  const [clientDraft, setClientDraft] = useState(''); // text being edited
  const [clientError, setClientError] = useState<string | null>(null);
  const [clientSaving, setClientSaving] = useState(false);
  const [speedLimitKbpsState, setSpeedLimitKbpsState] = useState<number | null>(null);
  const [speedDraft, setSpeedDraft] = useState('');
  const [speedError, setSpeedError] = useState<string | null>(null);
  const [speedSaving, setSpeedSaving] = useState(false);
  const [closeToTray, setCloseToTray] = useState(true);
  const [minimizeToTray, setMinimizeToTray] = useState(false);
  const hasPastedCookies = !!settings.youtubeCookies?.trim();

  useEffect(() => {
    let active = true;
    let unlisten: UnlistenFn | undefined;

    const applyAppSettings = (s: AppSettings) => {
      setDownloadFolder(s.downloadFolder);
      setClientSpec(s.ytdlpClients ?? '');
      setClientDraft(s.ytdlpClients ?? '');
      const limit = s.speedLimitKbps ?? null;
      setSpeedLimitKbpsState(limit);
      setSpeedDraft(limit ? String(limit) : '');
      setCloseToTray(s.closeToTray ?? true);
      setMinimizeToTray(s.minimizeToTray ?? false);
    };

    getSettings()
      .then(s => {
        if (active) applyAppSettings(s);
      })
      .catch(() => {
        if (active) setDownloadFolder(null);
      })
      .finally(() => {
        if (active) setFolderLoading(false);
      });

    listen<AppSettings>('settings-updated', event => {
      if (active) applyAppSettings(event.payload);
    })
      .then(fn => {
        if (active) {
          unlisten = fn;
        } else {
          fn();
        }
      })
      .catch(() => {});

    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  const saveSpeedLimit = async (limit: number | null) => {
    setSpeedSaving(true);
    setSpeedError(null);
    try {
      const saved = await setSpeedLimitKbps(limit);
      const next = saved.speedLimitKbps ?? null;
      setSpeedLimitKbpsState(next);
      setSpeedDraft(next ? String(next) : '');
    } catch (e) {
      setSpeedError(e instanceof Error ? e.message : 'Could not save speed limit.');
    } finally {
      setSpeedSaving(false);
    }
  };

  const applyCustomSpeedLimit = () => {
    const parsed = parseCustomSpeedLimitKbps(speedDraft);
    if (!parsed.ok) {
      setSpeedError(parsed.error);
      return;
    }
    saveSpeedLimit(parsed.value);
  };

  const toggleTraySetting = async (patch: { closeToTray?: boolean; minimizeToTray?: boolean }) => {
    const nextClose = patch.closeToTray ?? closeToTray;
    const nextMin = patch.minimizeToTray ?? minimizeToTray;
    setCloseToTray(nextClose);
    setMinimizeToTray(nextMin);
    try {
      await setTrayBehavior({ closeToTray: nextClose, minimizeToTray: nextMin });
    } catch (e) {
      console.error('Failed to save tray behavior:', e);
    }
  };

  const handleChangeFolder = async () => {
    setFolderPicking(true);
    try {
      const result = await pickDownloadFolder();
      if (result) setDownloadFolder(result.downloadFolder);
    } catch (err) {
      console.error('Failed to pick download folder:', err);
    } finally {
      setFolderPicking(false);
    }
  };

  const saveClients = async (value: string) => {
    const problem = validateClientChain(value);
    if (problem) {
      setClientError(problem);
      return;
    }
    setClientSaving(true);
    setClientError(null);
    try {
      const saved = await setYtdlpClients(value.trim() || null);
      setClientSpec(saved.ytdlpClients ?? '');
      setClientDraft(saved.ytdlpClients ?? '');
    } catch (e) {
      setClientError(e instanceof Error ? e.message : 'Could not save the client chain.');
    } finally {
      setClientSaving(false);
    }
  };

  const handleFormatChange = (format: AudioFormat) => {
    const defaultBitrate: Bitrate = format === 'flac' || format === 'wav' ? 'lossless' : '320k';
    onChange({ ...settings, format, bitrate: defaultBitrate });
  };

  const handleBitrateChange = (bitrate: Bitrate) => {
    onChange({ ...settings, bitrate });
  };

  const formats: { value: AudioFormat; label: string; ext: string }[] = [
    { value: 'flac', label: 'FLAC (Lossless)', ext: '.flac' },
    { value: 'mp3', label: 'MP3 (Standard)', ext: '.mp3' },
    { value: 'm4a', label: 'M4A (AAC Audio)', ext: '.m4a' },
    { value: 'opus', label: 'Opus (Efficient)', ext: '.opus' },
    { value: 'wav', label: 'WAV (Waveform)', ext: '.wav' },
    { value: 'mp4', label: 'MP4 Video', ext: '.mp4' },
  ];

  const bitrates: { value: Bitrate; label: string; desc: string }[] = [
    { value: '128k', label: '128 Kbps', desc: 'Basic quality, smaller file' },
    { value: '192k', label: '192 Kbps', desc: 'Standard quality, smaller file' },
    { value: '256k', label: '256 Kbps', desc: 'High quality, balanced file size' },
    { value: '320k', label: '320 Kbps', desc: 'Extreme quality, best for MP3/M4A' },
    { value: 'lossless', label: 'Lossless', desc: 'Original studio master quality' },
  ];

  const videoQualities: {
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

  const isLosslessOnly = settings.format === 'flac' || settings.format === 'wav';
  const isVideoFormat = settings.format === 'mp4';

  return (
    <div className="px-5 py-3 shadow-xl relative">
      <div className="flex items-center gap-3 mb-6">
        <Settings className="size-5 text-cream" />
        <h2 className="uppercase font-display">Export Configuration</h2>
      </div>

      <div className="flex flex-col gap-6">
        {/* Format selection */}
        <div>
          <label className="block text-xs text-olive uppercase tracking-[0.2em] mb-3 font-semibold">
            Output Format
          </label>
          <div className="grid grid-cols-2 gap-3">
            {formats.map(f => {
              const active = settings.format === f.value;
              return (
                <button
                  key={f.value}
                  id={`btn-format-${f.value}`}
                  type="button"
                  onClick={() => handleFormatChange(f.value)}
                  className={`flex flex-col items-start p-4 rounded-md text-left transition-all duration-300 cursor-pointer ${
                    active ? 'bg-olive' : 'bg-charcoal hover:bg-gold/20'
                  }`}
                >
                  {f.value === 'mp4' ? (
                    <FileVideo className={`w-5 h-5 mb-2 ${active ? 'text-gold' : 'text-cream'}`} />
                  ) : (
                    <FileAudio className={`w-5 h-5 mb-2 ${active ? 'text-gold' : 'text-cream'}`} />
                  )}
                  <span
                    className={`text-xs font-bold tracking-tight ${active ? 'text-gold' : 'text-cream'}`}
                  >
                    {f.label}
                  </span>
                  <span className="text-[9px] uppercase mt-1">{f.ext}</span>
                </button>
              );
            })}
          </div>
        </div>

        {/* Bitrate or Video Quality selection */}
        <div>
          <label className="block text-xs uppercase tracking-[0.2em] text-olive mb-3 font-semibold">
            {isVideoFormat ? 'Video Quality / Resolution' : 'Audio Quality (Bitrate)'}
          </label>
          {isVideoFormat ? (
            <div className="gap-3 grid grid-cols-2">
              {videoQualities.map(vq => {
                const active = (settings.videoQuality || 'best') === vq.value;
                return (
                  <button
                    key={vq.value}
                    id={`btn-video-quality-${vq.value}`}
                    type="button"
                    onClick={() => onChange({ ...settings, videoQuality: vq.value })}
                    className={`w-full flex items-center justify-between p-3.5 rounded-md text-left transition-all duration-300 cursor-pointer ${
                      active ? 'bg-olive' : 'bg-charcoal hover:text-gold'
                    }`}
                  >
                    <div>
                      <span
                        className={`font-semibold uppercase tracking-wider block ${active ? 'text-gold' : ''} `}
                      >
                        {vq.label}
                      </span>
                      <span className="text-xs text-cream mt-0.5 block">{vq.desc}</span>
                    </div>
                    <div
                      className={`w-4 h-4 rounded-full flex items-center justify-center ${
                        active ? 'bg-gold' : ''
                      }`}
                    >
                      {active && <div className="w-1.5 h-1.5 rounded-full" />}
                    </div>
                  </button>
                );
              })}
            </div>
          ) : isLosslessOnly ? (
            <div className="rounded p-5 h-40 flex flex-col justify-center items-center text-center text-olive">
              <Disc className="w-8 h-8 mb-3" />
              <p className="text-sm uppercase mb-1">Lossless Locked</p>
              <p className="text-xs max-w-60 leading-relaxed">
                {settings.format === 'flac' ? 'FLAC' : 'WAV'} is inherently lossless and ignores
                bitrate compressions.
              </p>
            </div>
          ) : (
            <div className="gap-3 grid grid-cols-2">
              {bitrates
                .filter(b => b.value !== 'lossless')
                .map(b => {
                  const active = settings.bitrate === b.value;
                  return (
                    <button
                      key={b.value}
                      id={`btn-bitrate-${b.value}`}
                      type="button"
                      onClick={() => handleBitrateChange(b.value)}
                      className={`w-full flex items-center justify-between p-3.5 rounded-md text-left transition-all duration-300 cursor-pointer ${
                        active ? 'bg-olive' : 'bg-charcoal hover:text-gold'
                      }`}
                    >
                      <div>
                        <span
                          className={`uppercase tracking-wider block ${active ? 'text-gold' : ''} `}
                        >
                          {b.label}
                        </span>
                        <span className="text-xs mt-0.5 block">{b.desc}</span>
                      </div>
                      <div
                        className={`w-4 h-4 rounded-full flex items-center justify-center ${
                          active ? 'bg-gold' : ''
                        }`}
                      >
                        {active && <div className="w-1.5 h-1.5 bg-black rounded-full" />}
                      </div>
                    </button>
                  );
                })}
            </div>
          )}

          {isLosslessOnly && (
            <div className="mt-4">
              <label className="block text-xs uppercase tracking-[0.3em] text-cream mb-2 font-semibold">
                Lossless Frequency (Sample Rate)
              </label>
              <div className="grid grid-cols-2 gap-3">
                {[
                  { value: '44100', label: '44.1 kHz', desc: 'CD Quality' },
                  { value: '48000', label: '48.0 kHz', desc: 'Studio Quality' },
                ].map(sr => {
                  const active = (settings.sampleRate || '44100') === sr.value;
                  return (
                    <button
                      key={sr.value}
                      type="button"
                      id={`btn-samplerate-${sr.value}`}
                      onClick={() =>
                        onChange({ ...settings, sampleRate: sr.value as '44100' | '48000' })
                      }
                      className={`flex flex-col items-start p-3 rounded-md text-left transition-all duration-300 cursor-pointer ${
                        active ? 'bg-olive' : 'bg-charcoal hover:text-gold'
                      }`}
                    >
                      <span className="text-xs font-bold tracking-tight">{sr.label}</span>
                      <span className="text-xs uppercase text-cream mt-1">{sr.desc}</span>
                    </button>
                  );
                })}
              </div>
            </div>
          )}
        </div>
      </div>

      {/* Batch download & Folder Organization settings */}
      <div className="border-t border-olive pt-6 mt-6">
        <label className="block text-sm uppercase tracking-[0.2em] mb-3 font-semibold">
          Tagging & Organization
        </label>

        {/* Naming Pattern */}
        <div className="mb-5">
          <span className="block text-xs font-black uppercase tracking-wider text-cream mb-1">
            File Naming Pattern
          </span>
          <span className="block text-xs text-rust leading-relaxed font-mono mb-3">
            Choose how output filenames are structured when saved or zipped.
          </span>
          <div className="grid grid-cols-1 sm:grid-cols-2 md:grid-cols-4 gap-2">
            {(
              [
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
              ] satisfies {
                id: NonNullable<DownloadSettings['namingPattern']>;
                label: string;
                example: string;
              }[]
            ).map(pattern => (
              <button
                key={pattern.id}
                type="button"
                id={`btn-naming-${pattern.id}`}
                onClick={() =>
                  onChange({
                    ...settings,
                    namingPattern: pattern.id,
                  })
                }
                className={`p-3 text-left rounded-md transition-all flex flex-col justify-between ${
                  (settings.namingPattern || 'artist_title') === pattern.id
                    ? 'bg-olive'
                    : 'bg-charcoal hover:text-gold'
                }`}
              >
                <span
                  className={`text-xs font-bold tracking-tight ${settings.namingPattern === pattern.id ? 'text-gold' : ''} `}
                >
                  {pattern.label}
                </span>
                <span className="text-[9px] text-cream/60 mt-1 truncate">{pattern.example}</span>
              </button>
            ))}
          </div>
        </div>

        {/* Folder Naming Pattern */}
        <div className="mb-5">
          <span className="block text-xs font-black uppercase tracking-wider text-cream mb-1">
            Folder Naming Pattern
          </span>
          <span className="block text-xs text-rust leading-relaxed font-mono mb-3">
            Choose how the containing folder is named for an album download. Playlists can&apos;t be
            attributed to one album or artist, so this only applies to albums.
          </span>
          <div className="grid grid-cols-1 sm:grid-cols-2 md:grid-cols-3 gap-2">
            {(
              [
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
              ] satisfies {
                id: NonNullable<DownloadSettings['folderNamingPattern']>;
                label: string;
                example: string;
              }[]
            ).map(pattern => (
              <button
                key={pattern.id}
                type="button"
                id={`btn-folder-naming-${pattern.id}`}
                onClick={() =>
                  onChange({
                    ...settings,
                    folderNamingPattern: pattern.id,
                  })
                }
                className={`p-3 text-left rounded-md transition-duration-300 flex flex-col justify-between ${
                  (settings.folderNamingPattern || 'album_artist') === pattern.id
                    ? 'bg-olive'
                    : 'bg-charcoal hover:text-gold'
                }`}
              >
                <span
                  className={`text-xs font-bold tracking-tight ${settings.folderNamingPattern === pattern.id ? 'text-gold' : ''} `}
                >
                  {pattern.label}
                </span>
                <span className="text-[9px] text-cream/60 mt-1 truncate">{pattern.example}</span>
              </button>
            ))}
          </div>
        </div>

        <div className="space-y-4">
          {/* Embed ID3 Tags Toggle */}
          <div className="flex items-start justify-between gap-4">
            <div className="flex flex-col gap-1">
              <span className="text-xs font-black uppercase tracking-wider text-cream">
                Embed ID3 Tags & Artwork
              </span>
              <span className="text-[10px] md:text-xs text-rust leading-relaxed">
                Embeds Title, Artist, Album, Year, Track Number, and High-Res Artwork directly into
                the audio file headers.
              </span>
            </div>
            <button
              type="button"
              id="btn-toggle-id3-tags"
              onClick={() =>
                onChange({
                  ...settings,
                  embedId3Tags: settings.embedId3Tags !== false ? false : true,
                })
              }
              className={`relative inline-flex h-5 w-9 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors duration-200 ease-in-out focus:outline-none ${
                settings.embedId3Tags !== false ? 'bg-olive' : 'bg-cream'
              }`}
            >
              <span
                className={`pointer-events-none inline-block h-4 w-4 bg-black transform rounded-full shadow ring-0 transition duration-200 ease-in-out ${
                  settings.embedId3Tags !== false ? 'translate-x-4' : 'translate-x-0'
                }`}
              />
            </button>
          </div>

          {/*Download Folder*/}
          <div className="flex items-start justify-between gap-4" id="download-folder-wrapper">
            <div className="flex flex-col gap-1 min-w-0">
              <span className="text-xs font-black uppercase tracking-wider text-cream">
                Download Folder
              </span>
              <span className="text-[10px] md:text-sm text-rust leading-relaxed truncate">
                {folderLoading
                  ? 'Loading…'
                  : downloadFolder ||
                    'No folder set — downloads will be blocked until you choose one.'}
              </span>
            </div>
            <button
              type="button"
              id="btn-change-download-folder"
              onClick={handleChangeFolder}
              disabled={folderPicking}
              className="shrink-0 px-3 py-2 bg-gold/40 rounded-sm text-[10px] font-black uppercase tracking-wider transition-all duration-200 flex items-center gap-2 cursor-pointer disabled:opacity-40"
            >
              {folderPicking ? (
                <RefreshCw className="w-3.5 h-3.5 animate-spin" />
              ) : (
                <FolderOpen className="w-3.5 h-3.5" />
              )}
              {downloadFolder ? 'Change' : 'Choose'}
            </button>
          </div>

          {/* Skip Missing Tracks Toggle */}
          <div className="flex items-start justify-between gap-4">
            <div className="flex flex-col gap-1">
              <span className="text-xs font-black uppercase tracking-wider text-cream">
                Skip Missing Tracks
              </span>
              <span className="text-[10px] md:text-sm text-rust leading-relaxed">
                Automatically skip tracks that are unavailable or fail to download instead of
                aborting the batch.
              </span>
            </div>
            <button
              type="button"
              id="btn-toggle-skip-missing"
              onClick={() =>
                onChange({ ...settings, skipMissingTracks: !settings.skipMissingTracks })
              }
              className={`relative inline-flex h-5 w-9 shrink-0 cursor-pointer border-2 border-transparent rounded-full transition-colors duration-300 ease-in-out focus:outline-none ${
                settings.skipMissingTracks ? 'bg-olive' : 'bg-cream'
              }`}
            >
              <span
                className={`pointer-events-none inline-block h-4 w-4 transform bg-black rounded-full shadow ring-0 transition duration-200 ease-in-out ${
                  settings.skipMissingTracks ? 'translate-x-4' : 'translate-x-0'
                }`}
              />
            </button>
          </div>

          {/* Batch Download Concurrency */}
          <div className="flex flex-col gap-2" id="concurrency-wrapper">
            <div className="flex items-start justify-between gap-4">
              <div className="flex flex-col gap-1 min-w-0">
                <span className="text-xs font-black uppercase tracking-wider text-cream">
                  Parallel Downloads
                </span>
                <span className="text-[10px] md:text-sm text-rust leading-relaxed">
                  Each track spawns its own download and conversion process, so this mostly trades
                  CPU load and connection count for speed — not just bandwidth. Lower it if your
                  machine struggles or downloads stall.
                </span>
              </div>
              <span className="shrink-0 text-sm font-mono text-gold tabular-nums">
                {settings.concurrency ?? DEFAULT_CONCURRENCY}
              </span>
            </div>
            <input
              type="range"
              id="input-concurrency"
              min={MIN_CONCURRENCY}
              max={MAX_CONCURRENCY}
              step={1}
              value={settings.concurrency ?? DEFAULT_CONCURRENCY}
              onChange={e => onChange({ ...settings, concurrency: Number(e.target.value) })}
              className="w-full accent-olive cursor-pointer"
            />
            <div className="flex justify-between text-[9px] text-cream/40 uppercase tracking-wider">
              <span>{MIN_CONCURRENCY} · Gentle</span>
              <span>{MAX_CONCURRENCY} · Max</span>
            </div>
          </div>

          {/* Network Speed Cap */}
          <div className="flex flex-col gap-2" id="speed-limit-wrapper">
            <div className="flex items-start justify-between gap-4">
              <div className="flex flex-col gap-1 min-w-0">
                <span className="text-xs font-black uppercase tracking-wider text-cream">
                  Network Speed Cap
                </span>
                <span className="text-[10px] md:text-sm text-rust leading-relaxed">
                  Caps total download bandwidth across parallel workers so downloads don&apos;t
                  saturate your connection. Also adjustable from the titlebar or tray menu.
                </span>
              </div>
              <span className="shrink-0 text-xs font-mono text-gold tabular-nums">
                {formatSpeedLimitKbps(speedLimitKbpsState)}
              </span>
            </div>

            <div className="grid grid-cols-3 sm:grid-cols-4 gap-2">
              {SPEED_LIMIT_PRESETS.map(preset => {
                const active = (speedLimitKbpsState ?? null) === preset.value;
                return (
                  <button
                    key={preset.label}
                    type="button"
                    id={`btn-speed-limit-${preset.value ?? 'unlimited'}`}
                    disabled={speedSaving}
                    onClick={() => saveSpeedLimit(preset.value)}
                    className={`p-2 rounded-sm text-xs font-mono transition-all cursor-pointer disabled:opacity-40 ${
                      active ? 'bg-olive text-gold' : 'bg-charcoal text-cream/80 hover:text-gold'
                    }`}
                  >
                    {preset.label}
                  </button>
                );
              })}
            </div>

            <div className="flex gap-2 mt-1">
              <input
                id="input-settings-speed-limit"
                type="number"
                min={MIN_SPEED_LIMIT_KBPS}
                max={MAX_SPEED_LIMIT_KBPS}
                step={64}
                value={speedDraft}
                onChange={e => {
                  setSpeedDraft(e.target.value);
                  setSpeedError(null);
                }}
                onKeyDown={e => {
                  if (e.key === 'Enter') applyCustomSpeedLimit();
                }}
                placeholder="Custom cap in KB/s (leave empty for unlimited)"
                className="no-spinner flex-1 min-w-0 p-2.5 bg-charcoal border-2 border-rust/30 rounded-md text-[10px] font-mono placeholder-cream/30 focus:outline-none focus:border-olive/40 transition-all"
              />
              <button
                type="button"
                id="btn-apply-speed-limit"
                disabled={speedSaving}
                onClick={applyCustomSpeedLimit}
                className="text-sm underline underline-offset-3 cursor-pointer hover:text-olive w-30"
              >
                Apply
              </button>
            </div>
            {speedError && <p className="text-xs text-rust">{speedError}</p>}
          </div>

          {/* System Tray Behavior */}
          <div className="flex items-start justify-between gap-4 pt-2 border-t border-olive/30">
            <div className="flex flex-col gap-1">
              <span className="text-xs font-black uppercase tracking-wider text-cream">
                Close to System Tray
              </span>
              <span className="text-[10px] md:text-sm text-rust leading-relaxed">
                Clicking the close button hides Sonic Ripper to the tray instead of exiting. Use
                Quit in the tray menu to close completely.
              </span>
            </div>
            <button
              type="button"
              id="btn-toggle-close-to-tray"
              onClick={() => toggleTraySetting({ closeToTray: !closeToTray })}
              className={`relative inline-flex h-5 w-9 shrink-0 cursor-pointer border-2 border-transparent rounded-full transition-colors duration-300 ease-in-out focus:outline-none ${
                closeToTray ? 'bg-olive' : 'bg-cream'
              }`}
            >
              <span
                className={`pointer-events-none inline-block h-4 w-4 transform bg-black rounded-full shadow ring-0 transition duration-200 ease-in-out ${
                  closeToTray ? 'translate-x-4' : 'translate-x-0'
                }`}
              />
            </button>
          </div>

          <div className="flex items-start justify-between gap-4">
            <div className="flex flex-col gap-1">
              <span className="text-xs font-black uppercase tracking-wider text-cream">
                Minimize to System Tray
              </span>
              <span className="text-[10px] md:text-sm text-rust leading-relaxed">
                Clicking the minimize button hides the window to the tray instead of the taskbar.
              </span>
            </div>
            <button
              type="button"
              id="btn-toggle-minimize-to-tray"
              onClick={() => toggleTraySetting({ minimizeToTray: !minimizeToTray })}
              className={`relative inline-flex h-5 w-9 shrink-0 cursor-pointer border-2 border-transparent rounded-full transition-colors duration-300 ease-in-out focus:outline-none ${
                minimizeToTray ? 'bg-olive' : 'bg-cream'
              }`}
            >
              <span
                className={`pointer-events-none inline-block h-4 w-4 transform bg-black rounded-full shadow ring-0 transition duration-200 ease-in-out ${
                  minimizeToTray ? 'translate-x-4' : 'translate-x-0'
                }`}
              />
            </button>
          </div>
        </div>
      </div>

      {/* Bypass Bot Detection Section */}
      <div className="mt-6 pt-6">
        <label className="block text-sm uppercase tracking-[0.2em] text-gold mb-2 font-semibold">
          Bypass YouTube Bot Block
        </label>

        <div className="flex flex-col gap-4">
          {/* Browser Profile extraction option */}
          <div>
            <p className="text-[9px] md:text-xs text-rust mb-3 leading-relaxed">
              Extract session cookies automatically from your active browser profile.
            </p>
            <select
              id="browser-cookies-select"
              value={settings.cookiesFromBrowser || ''}
              onChange={e => {
                const val = e.target.value;
                onChange({ ...settings, cookiesFromBrowser: val || undefined });
              }}
              className="w-full p-3 text-[10px] text-charcoal transition-all cursor-pointer"
            >
              <option value="">-- None (Use Manual Paste) --</option>
              <option value="chrome">Google Chrome</option>
              <option value="firefox">Mozilla Firefox</option>
              <option value="safari">Apple Safari</option>
              <option value="edge">Microsoft Edge</option>
              <option value="brave">Brave Browser</option>
              <option value="opera">Opera</option>
              <option value="vivaldi">Vivaldi</option>
            </select>
          </div>

          {/* Manual paste fallback */}
          {!settings.cookiesFromBrowser && (
            <div>
              <span className="block text-xs uppercase tracking-[0.2em] mb-2 font-semibold">
                Or Paste Netscape Cookies
              </span>
              {hasPastedCookies && !isEditingCookies ? (
                <div className="p-4 rounded-none flex flex-col gap-2">
                  <span className="block text-xs uppercase tracking-wide text-gold font-bold">
                    Cookies Saved
                  </span>
                  <p className="text-xs text-cream/50 leading-relaxed">
                    A pasted Netscape cookies file is stored and will be used for authenticated
                    requests.
                  </p>
                  <div className="flex gap-2 mt-1">
                    <button
                      type="button"
                      id="btn-replace-cookies"
                      onClick={() => setIsEditingCookies(true)}
                      className="px-3 py-1.5 bg-gold/40 rounded-sm text-[10px] font-black uppercase tracking-wider cursor-pointer"
                    >
                      Replace
                    </button>
                    <button
                      type="button"
                      id="btn-clear-cookies"
                      onClick={() => onChange({ ...settings, youtubeCookies: '' })}
                      className="px-3 py-1.5 bg-rust/40 rounded-sm text-[10px] font-black uppercase tracking-wider cursor-pointer"
                    >
                      Clear
                    </button>
                  </div>
                </div>
              ) : (
                <>
                  <p className="text-xs mb-3 leading-relaxed">
                    Manually paste your Netscape cookies file text if browser extraction is not
                    available on your current device setup.
                  </p>
                  <textarea
                    id="cookies-text-input"
                    value={settings.youtubeCookies || ''}
                    onChange={e => onChange({ ...settings, youtubeCookies: e.target.value })}
                    placeholder={`# Netscape HTTP Cookie File .youtube.com	TRUE	/	TRUE	1791234567	__Secure-3PSID	AIzaSy...`}
                    rows={5}
                    className="w-full p-3 bg-charcoal border-2 border-rust/30 rounded-md text-[10px] placeholder-cream/30 focus:outline-none focus:border-olive/40 transition-all"
                  />
                  {hasPastedCookies && (
                    <button
                      type="button"
                      id="btn-done-editing-cookies"
                      onClick={() => setIsEditingCookies(false)}
                      className="mt-2 text-[10px] uppercase tracking-wider underline text-cream/60 cursor-pointer"
                    >
                      Done
                    </button>
                  )}
                </>
              )}
            </div>
          )}

          {settings.cookiesFromBrowser && (
            <div className="p-4 rounded-none flex flex-col justify-center">
              <span className="block text-xs uppercase tracking-wide text-gold mb-1 font-bold">
                Browser Extract Mode: {settings.cookiesFromBrowser.toUpperCase()}
              </span>
              <p className="text-xs text-cream/50 leading-relaxed">
                The download engine will dynamically parse cookies from your active{' '}
                {settings.cookiesFromBrowser} profile on request.
              </p>
              <p className="text-xs text-gold/80 leading-relaxed mt-2">
                <strong>Tip:</strong> if downloads intermittently fail to read cookies, close{' '}
                {settings.cookiesFromBrowser} first — it locks its cookie database while running,
                which can block extraction.
              </p>
            </div>
          )}
        </div>
      </div>

      {/* Download engine (advanced): which YouTube clients yt-dlp may use */}
      <details className="border-t border-olive pt-6 mt-6" id="advanced-engine">
        <summary className="text-sm uppercase tracking-[0.2em] font-semibold cursor-pointer select-none">
          Advanced: Download Engine
        </summary>
        <div className="mt-4 flex flex-col gap-3">
          <p className="text-[10px] md:text-xs text-rust leading-relaxed">
            YouTube keeps changing which request &quot;clients&quot; it accepts. By default the app
            tries yt-dlp&apos;s own choice first and falls back automatically. Only change this if
            downloads keep failing. Applies to the next download.
          </p>

          {CLIENT_PRESETS.map(preset => {
            const active = clientSpec === preset.value;
            return (
              <button
                key={preset.value || 'automatic'}
                type="button"
                id={`btn-ytdlp-clients-${preset.value || 'automatic'}`}
                disabled={clientSaving}
                onClick={() => saveClients(preset.value)}
                className={`w-full flex items-center justify-between p-3.5 rounded-md border-2 text-left transition-all duration-300 cursor-pointer disabled:opacity-40 ${
                  active ? 'border-gold' : 'border-rust opacity-60 hover:opacity-100'
                }`}
              >
                <div>
                  <span className={`uppercase tracking-wider block ${active ? 'text-gold' : ''}`}>
                    {preset.label}
                  </span>
                  <span className="text-xs mt-0.5 block">{preset.desc}</span>
                </div>
                <div
                  className={`w-4 h-4 rounded-full flex items-center justify-center ${
                    active ? 'bg-gold' : 'border'
                  }`}
                >
                  {active && <div className="w-1.5 h-1.5 bg-black rounded-full" />}
                </div>
              </button>
            );
          })}

          <div>
            <span className="block text-xs font-black uppercase tracking-wider text-cream mb-1">
              Custom client chain
            </span>
            <span className="block text-[10px] md:text-xs text-rust leading-relaxed font-mono mb-2">
              Attempts separated by &quot;;&quot; and tried in order. Example:
              default;android,web;tv
            </span>
            <div className="flex gap-2">
              <input
                id="input-ytdlp-clients"
                type="text"
                value={clientDraft}
                onChange={e => {
                  setClientDraft(e.target.value);
                  setClientError(null);
                }}
                onKeyDown={e => {
                  if (e.key === 'Enter') saveClients(clientDraft);
                }}
                placeholder="default;android,web;tv"
                spellCheck={false}
                autoComplete="off"
                className="flex-1 min-w-0 p-3 bg-charcoal border-2 border-rust/30 rounded-md text-[10px] font-mono placeholder-cream/30 focus:outline-none focus:border-olive/40 transition-all"
              />
              <button
                type="button"
                id="btn-apply-ytdlp-clients"
                disabled={clientSaving || clientDraft.trim() === clientSpec}
                onClick={() => saveClients(clientDraft)}
                className="shrink-0 px-3 py-2 bg-gold/40 rounded-sm text-[10px] font-black uppercase tracking-wider flex items-center gap-2 cursor-pointer disabled:opacity-40"
              >
                {clientSaving && <RefreshCw className="w-3.5 h-3.5 animate-spin" />}
                Apply
              </button>
            </div>
            {clientError && <p className="mt-2 text-xs text-rust">{clientError}</p>}
          </div>
        </div>
      </details>
    </div>
  );
}
