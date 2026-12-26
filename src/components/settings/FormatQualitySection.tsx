import { memo } from 'react';
import { Disc, FileAudio, FileVideo } from 'lucide-react';
import type { AudioFormat, Bitrate } from '../../types';
import { useAppSettings } from '../../context/AppSettingsContext';
import { FORMATS, LOSSY_BITRATES, SAMPLE_RATES, VIDEO_QUALITIES } from './constants';

function FormatQualitySection() {
  const { settings, updateSettings } = useAppSettings();

  const isLosslessOnly = settings.format === 'flac' || settings.format === 'wav';
  const isVideoFormat = settings.format === 'mp4';

  const handleFormatChange = (format: AudioFormat) => {
    const defaultBitrate: Bitrate = format === 'flac' || format === 'wav' ? 'lossless' : '320k';
    updateSettings({ ...settings, format, bitrate: defaultBitrate });
  };

  const handleBitrateChange = (bitrate: Bitrate) => {
    updateSettings({ ...settings, bitrate });
  };

  return (
    <div className="flex flex-col gap-6">
      <div>
        <label className="block text-xs text-olive uppercase tracking-[0.2em] mb-3 font-semibold">
          Output Format
        </label>
        <div className="grid grid-cols-2 gap-3">
          {FORMATS.map(f => {
            const active = settings.format === f.value;
            return (
              <button
                key={f.value}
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

      <div>
        <label className="block text-xs uppercase tracking-[0.2em] text-olive mb-3 font-semibold">
          {isVideoFormat ? 'Video Quality / Resolution' : 'Audio Quality (Bitrate)'}
        </label>
        {isVideoFormat ? (
          <div className="gap-3 grid grid-cols-2">
            {VIDEO_QUALITIES.map(vq => {
              const active = (settings.videoQuality || 'best') === vq.value;
              return (
                <button
                  key={vq.value}
                  type="button"
                  onClick={() => updateSettings({ ...settings, videoQuality: vq.value })}
                  className={`w-full flex items-center justify-between p-3.5 rounded-md text-left transition-all duration-300 cursor-pointer ${
                    active ? 'bg-olive' : 'bg-charcoal hover:text-gold'
                  }`}
                >
                  <div>
                    <span
                      className={`font-semibold uppercase tracking-wider block ${active ? 'text-gold' : ''}`}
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
            {LOSSY_BITRATES.map(b => {
              const active = settings.bitrate === b.value;
              return (
                <button
                  key={b.value}
                  type="button"
                  onClick={() => handleBitrateChange(b.value)}
                  className={`w-full flex items-center justify-between p-3.5 rounded-md text-left transition-all duration-300 cursor-pointer ${
                    active ? 'bg-olive' : 'bg-charcoal hover:text-gold'
                  }`}
                >
                  <div>
                    <span className={`uppercase tracking-wider block ${active ? 'text-gold' : ''}`}>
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
              {SAMPLE_RATES.map(sr => {
                const active = (settings.sampleRate || '44100') === sr.value;
                return (
                  <button
                    key={sr.value}
                    type="button"
                    onClick={() => updateSettings({ ...settings, sampleRate: sr.value })}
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
  );
}

export default memo(FormatQualitySection);
