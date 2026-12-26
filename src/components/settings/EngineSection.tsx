import { memo, useState } from 'react';
import { RefreshCw } from 'lucide-react';
import { useAppSettings } from '../../context/AppSettingsContext';
import { CLIENT_PRESETS, validateClientChain } from './constants';

function EngineSection() {
  const { appSettings, saveYtdlpClients } = useAppSettings();
  const clientSpec = appSettings?.ytdlpClients ?? '';

  const [draftState, setDraftState] = useState<{ base: string; value: string } | null>(null);
  const clientDraft = draftState && draftState.base === clientSpec ? draftState.value : clientSpec;
  const setClientDraft = (value: string) => setDraftState({ base: clientSpec, value });

  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  const saveClients = async (value: string) => {
    const problem = validateClientChain(value);
    if (problem) {
      setError(problem);
      return;
    }
    setSaving(true);
    setError(null);
    try {
      await saveYtdlpClients(value.trim() || null);
      setDraftState(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Could not save the client chain.');
    } finally {
      setSaving(false);
    }
  };

  return (
    <details className="border-t border-olive pt-6 mt-6">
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
              disabled={saving}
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
            Attempts separated by &quot;;&quot; and tried in order. Example: default;android,web;tv
          </span>
          <div className="flex gap-2">
            <input
              id="input-ytdlp-clients"
              type="text"
              value={clientDraft}
              onChange={e => {
                setClientDraft(e.target.value);
                setError(null);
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
              disabled={saving || clientDraft.trim() === clientSpec}
              onClick={() => saveClients(clientDraft)}
              className="shrink-0 px-3 py-2 bg-gold/40 rounded-sm text-[10px] font-black uppercase tracking-wider flex items-center gap-2 cursor-pointer disabled:opacity-40"
            >
              {saving && <RefreshCw className="w-3.5 h-3.5 animate-spin" />}
              Apply
            </button>
          </div>
          {error && <p className="mt-2 text-xs text-rust">{error}</p>}
        </div>
      </div>
    </details>
  );
}

export default memo(EngineSection);
