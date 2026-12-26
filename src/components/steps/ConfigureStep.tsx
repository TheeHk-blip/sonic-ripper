import { memo } from 'react';
import { motion } from 'motion/react';
import { ArrowRight, AudioLines } from 'lucide-react';
import type { AnalysisResult } from '../../hooks/useAnalyzeSource';
import SettingsPanel from '../SettingsPanel';

interface ConfigureStepProps {
  analysis: AnalysisResult;
  onBack: () => void;
  onContinue: () => void;
}

function ConfigureStep({ analysis, onBack, onContinue }: ConfigureStepProps) {
  const { tracks, isPlaylist, playlistName } = analysis;

  return (
    <motion.div
      key="step-configure"
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      exit={{ opacity: 0 }}
      transition={{ duration: 0.4, ease: 'easeOut' }}
      className="h-full overflow-y-auto md:overflow-hidden"
    >
      <div className="grid grid-cols-1 md:grid-cols-2 md:h-full items-start">
        <div className="md:h-full overflow-y-auto">
          <section className="md:border-b md:border-olive">
            <span className="font-display uppercase font-bold flex items-center gap-2 px-2.5 py-3 mb-5">
              <span className="w-1.5 h-1.5" /> Found and ready
            </span>

            {isPlaylist ? (
              <div className="flex items-center gap-4 pl-10">
                <div className="size-16 shrink-0">
                  {tracks.length > 1 ? (
                    <div className="w-full h-full grid grid-cols-2 grid-rows-2 gap-0.5 rounded">
                      {tracks.slice(0, 4).map(track => (
                        <img
                          key={track.id}
                          src={track.coverUrl}
                          alt={track.title}
                          loading="lazy"
                          decoding="async"
                          referrerPolicy="no-referrer"
                          className="w-full h-full object-cover"
                        />
                      ))}
                    </div>
                  ) : (
                    <div className="w-full h-full flex items-center justify-center">
                      <AudioLines className="size-5 text-rust" />
                    </div>
                  )}
                </div>
                <span className="font-display text-2xl">{playlistName}</span>
              </div>
            ) : (
              <div className="flex items-center gap-4 pl-10">
                <img
                  src={tracks[0]?.coverUrl}
                  alt={tracks[0]?.title}
                  loading="lazy"
                  decoding="async"
                  referrerPolicy="no-referrer"
                  width={64}
                  height={64}
                  className="w-16 h-16 object-cover shrink-0"
                />
                <div className="min-w-0">
                  <p className="text-lg font-semibold truncate">{tracks[0]?.title}</p>
                  <p className="text-[12px] font-display md:text-[14px] mt-0.5 truncate">
                    {tracks[0]?.artist}
                  </p>
                </div>
              </div>
            )}

            <div className="flex flex-row items-center justify-between px-3 my-6">
              <button
                type="button"
                onClick={onBack}
                className="p-2 text-xs md:text-[13px] bg-olive rounded-md uppercase transition-colors cursor-pointer"
              >
                ← Back
              </button>

              <button
                type="button"
                onClick={onContinue}
                className="flex text-xs md:text-[13px] items-center gap-2.5 p-2 text-rust bg-charcoal hover:ring-2 hover:ring-rust rounded-md uppercase tracking-wide transition-all duration-300 cursor-pointer"
              >
                <span>Continue to Download</span>
                <ArrowRight className="size-5" />
              </button>
            </div>
          </section>
        </div>

        <div
          className="md:h-full overflow-y-auto md:border-l md:border-olive"
          style={{ scrollbarWidth: 'thin', scrollbarColor: 'var(--color-gold)' }}
        >
          <SettingsPanel />
        </div>
      </div>
    </motion.div>
  );
}

export default memo(ConfigureStep);
