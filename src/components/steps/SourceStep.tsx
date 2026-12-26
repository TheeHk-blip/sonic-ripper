import { memo } from 'react';
import { motion, AnimatePresence } from 'motion/react';
import { AlertCircle, ArrowRight, RefreshCw, Search, Sparkles, X } from 'lucide-react';
import { useAnalyzeSource, type AnalysisResult } from '../../hooks/useAnalyzeSource';
import ProgressBar from '../ui/ProgressBar';
import { SpotifyPathfinderSettings } from '../PathFinderSettings';

interface SourceStepProps {
  onAnalyzed: (result: AnalysisResult) => void;
}

function SourceStep({ onAnalyzed }: SourceStepProps) {
  const {
    sourceInput,
    setSourceInput,
    isAnalyzing,
    analyzePercent,
    loadingPhrase,
    error,
    clearError,
    handleAnalyze,
  } = useAnalyzeSource(onAnalyzed);

  return (
    <motion.div
      key="step-source"
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      transition={{ duration: 0.4, ease: 'easeOut' }}
      className="h-full overflow-y-auto p-5"
    >
      <section className="shadow-xl h-full my-auto relative">
        <span className="uppercase font-display text-rust font-bold flex items-center mb-2">
          Add a source
        </span>

        <form onSubmit={handleAnalyze} className="space-y-4 w-full">
          <div className="flex flex-row items-center justify-between w-full gap-5">
            <div className="flex flex-1 flex-row items-center border-2 border-rust rounded-sm">
              <div className="h-full bg-rust p-2 justify-start">
                <Search className="size-7" />
              </div>
              <input
                type="text"
                name="sourceInput"
                value={sourceInput}
                onChange={e => {
                  setSourceInput(e.target.value);
                  clearError();
                }}
                placeholder="Paste a Spotify/Youtube link or search directly..."
                className="justify-start flex-1 py-2 px-3 outline-none transition-all"
                disabled={isAnalyzing}
              />
              {sourceInput && (
                <button
                  type="button"
                  onClick={() => {
                    setSourceInput('');
                    clearError();
                  }}
                  disabled={isAnalyzing}
                  className="flex justify-end h-full bg-rust/30 hover:bg-rust/90 active:scale-102 p-2 transition-all duration-300 items-center cursor-pointer disabled:opacity-40"
                  title="Clear"
                >
                  <X className="size-7" />
                </button>
              )}
            </div>

            <button
              type="submit"
              disabled={isAnalyzing || !sourceInput}
              className="px-5 py-2.5 w-28.75 font-medium bg-olive/60 hover:bg-olive rounded-sm active:scale-98 transition-all duration-300 flex items-center justify-center gap-2 cursor-pointer disabled:opacity-30 disabled:cursor-not-allowed"
            >
              {isAnalyzing ? (
                <RefreshCw className="size-5 animate-spin" />
              ) : (
                <>
                  Search
                  <ArrowRight className="w-3.5 h-3.5" />
                </>
              )}
            </button>
          </div>
        </form>

        <AnimatePresence>
          {error && (
            <motion.div
              initial={{ opacity: 0, y: -8 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: -8 }}
              className="mt-4 p-4 text-xs flex items-start gap-3"
            >
              <AlertCircle className="w-5 h-5 shrink-0 mt-0.5 text-status-failed" />
              <p className="leading-normal">{error}</p>
            </motion.div>
          )}
        </AnimatePresence>

        <AnimatePresence>
          {isAnalyzing && (
            <motion.div
              initial={{ opacity: 0, y: 12 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0 }}
              className="mt-6 p-8 text-center flex flex-col items-center justify-center"
            >
              <div className="relative mb-5">
                <div className="w-12 h-12 rounded-full animate-spin" />
                <Sparkles className="size-10 absolute inset-0 m-auto animate-pulse" />
              </div>
              <h3 className="font-display uppercase tracking-[0.25em] mb-2">
                Analyzing Catalog Metadata
              </h3>
              {analyzePercent !== null ? (
                <div className="w-full max-w-md">
                  <ProgressBar
                    value={analyzePercent}
                    heightClassName="h-2"
                    trackClassName="rounded-sm bg-olive/30"
                    fillClassName="bg-gold"
                    transitionClassName="transition-transform duration-200 ease-out"
                  />
                </div>
              ) : (
                <p className="h-5 transition-all duration-300">{loadingPhrase}</p>
              )}
            </motion.div>
          )}
        </AnimatePresence>

        <SpotifyPathfinderSettings />
      </section>
    </motion.div>
  );
}

export default memo(SourceStep);
