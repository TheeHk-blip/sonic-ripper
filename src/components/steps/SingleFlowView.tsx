import { memo, useCallback, useRef, useState } from 'react';
import type { AnalysisResult } from '../../hooks/useAnalyzeSource';
import type { Track } from '../../types';
import StepProgress, { type FlowStep } from '../StepProgress';
import SourceStep from './SourceStep';
import ConfigureStep from './ConfigureStep';
import ResultsStep from './ResultsStep';

interface SingleFlowViewProps {
  onPlayTrack: (track: Track) => void;
  activeTrackId?: string | null;
}

function SingleFlowView({ onPlayTrack, activeTrackId }: SingleFlowViewProps) {
  const [step, setStep] = useState<FlowStep>('source');
  const [analysis, setAnalysis] = useState<{ id: number; data: AnalysisResult } | null>(null);
  const nextIdRef = useRef(1);

  const handleAnalyzed = useCallback((data: AnalysisResult) => {
    const id = nextIdRef.current++;
    setAnalysis({ id, data });
    setStep('configure');
  }, []);

  const goToSource = useCallback(() => {
    setStep('source');
    setAnalysis(null);
  }, []);

  const goToConfigure = useCallback(() => setStep('configure'), []);
  const goToResults = useCallback(() => setStep('results'), []);

  return (
    <div className="flex flex-col h-full min-h-0">
      <div className="sticky top-0 z-20 mb-2 bg-charcoal/90 rounded-2xl shrink-0">
        <StepProgress current={step} />
      </div>

      <div className="w-full relative flex-1 min-h-0 bg-charcoal/70 rounded-sm overflow-hidden">
        {step === 'source' && <SourceStep onAnalyzed={handleAnalyzed} />}

        {step === 'configure' && analysis && (
          <ConfigureStep analysis={analysis.data} onBack={goToSource} onContinue={goToResults} />
        )}

        {analysis && (
          <div className={step === 'results' ? 'h-full' : 'hidden'}>
            <ResultsStep
              key={analysis.id}
              analysis={analysis.data}
              onBack={goToConfigure}
              onStartOver={goToSource}
              onPlayTrack={onPlayTrack}
              activeTrackId={activeTrackId}
            />
          </div>
        )}
      </div>
    </div>
  );
}

export default memo(SingleFlowView);
