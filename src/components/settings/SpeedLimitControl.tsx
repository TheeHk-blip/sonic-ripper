import { memo, useState } from 'react';
import { useAppSettings } from '../../context/AppSettingsContext';
import {
  formatSpeedLimitKbps,
  MAX_SPEED_LIMIT_KBPS,
  MIN_SPEED_LIMIT_KBPS,
  parseCustomSpeedLimitKbps,
  SPEED_LIMIT_PRESETS,
} from '../../lib/network';

interface SpeedLimitControlProps {
  variant?: 'panel' | 'popover';
  /** Current limit override (e.g. from `network-status` event in the popover). */
  currentLimitKbps?: number | null;
}

function SpeedLimitControl({ variant = 'panel', currentLimitKbps }: SpeedLimitControlProps) {
  const { appSettings, saveSpeedLimit: persistSpeedLimit } = useAppSettings();
  const limitKbps =
    currentLimitKbps !== undefined ? currentLimitKbps : (appSettings?.speedLimitKbps ?? null);

  const savedDraft = limitKbps ? String(limitKbps) : '';
  const [draftState, setDraftState] = useState<{ base: string; value: string } | null>(null);
  const draft = draftState && draftState.base === savedDraft ? draftState.value : savedDraft;
  const setDraft = (value: string) => setDraftState({ base: savedDraft, value });

  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const applyLimit = async (next: number | null) => {
    setSaving(true);
    setError(null);
    try {
      await persistSpeedLimit(next);
      setDraftState(null);
    } catch (err) {
      setError(
        err instanceof Error
          ? err.message
          : variant === 'panel'
            ? 'Could not save speed limit.'
            : String(err)
      );
    } finally {
      setSaving(false);
    }
  };

  const applyCustom = () => {
    const parsed = parseCustomSpeedLimitKbps(draft);
    if (!parsed.ok) {
      setError(parsed.error);
      return;
    }
    applyLimit(parsed.value);
  };

  if (variant === 'popover') {
    return (
      <>
        <div className="mt-2.5">
          <div className="flex items-center justify-between text-[11px] font-medium uppercase tracking-wider text-cream/60 mb-1.5">
            <span>Bandwidth Cap</span>
            <span className="text-gold font-mono">{formatSpeedLimitKbps(limitKbps)}</span>
          </div>

          <div className="grid grid-cols-3 gap-1.5">
            {SPEED_LIMIT_PRESETS.map(preset => {
              const active = (limitKbps ?? null) === preset.value;
              return (
                <button
                  key={preset.label}
                  type="button"
                  disabled={saving}
                  onClick={() => applyLimit(preset.value)}
                  className={`px-2 py-1 rounded-sm text-[10px] font-mono transition-colors cursor-pointer disabled:opacity-40 ${
                    active ? 'bg-olive text-gold' : 'bg-brown/50 text-cream/80 hover:text-cream'
                  }`}
                >
                  {preset.label}
                </button>
              );
            })}
          </div>
        </div>

        <div className="mt-3 pt-2.5 border-t border-cream/10">
          <label
            htmlFor="input-speed-limit-kbps"
            className="block text-[10px] uppercase tracking-wider text-cream/60 mb-1"
          >
            Custom Cap (KB/s)
          </label>
          <div className="flex gap-1.5">
            <input
              id="input-speed-limit-kbps"
              type="number"
              min={MIN_SPEED_LIMIT_KBPS}
              max={MAX_SPEED_LIMIT_KBPS}
              step={64}
              value={draft}
              onChange={e => {
                setDraft(e.target.value);
                setError(null);
              }}
              onKeyDown={e => {
                if (e.key === 'Enter') applyCustom();
              }}
              placeholder="e.g. 1500 (empty = unlimited)"
              className="no-spinner flex-1 min-w-0 px-2 py-1 bg-brown/60 rounded-sm text-xs font-mono text-cream placeholder-cream/30 focus:outline-none focus:border-gold"
            />
            <button
              type="button"
              disabled={saving}
              onClick={applyCustom}
              className="shrink-0 px-2.5 py-1 bg-gold/80 hover:bg-gold text-charcoal rounded-sm text-[10px] font-black uppercase tracking-wider cursor-pointer disabled:opacity-40 flex items-center gap-1"
            >
              Set
            </button>
          </div>
          {error && <p className="mt-1 text-[10px] text-rust">{error}</p>}
        </div>
      </>
    );
  }

  return (
    <div className="flex flex-col gap-2" id="speed-limit-wrapper">
      <div className="flex items-start justify-between gap-4">
        <div className="flex flex-col gap-1 min-w-0">
          <span className="text-xs font-black uppercase tracking-wider text-cream">
            Network Speed Cap
          </span>
          <span className="text-[10px] md:text-sm text-rust leading-relaxed">
            Caps total download bandwidth across parallel workers so downloads don&apos;t saturate
            your connection. Also adjustable from the titlebar or tray menu.
          </span>
        </div>
        <span className="shrink-0 text-xs font-mono text-gold tabular-nums">
          {formatSpeedLimitKbps(limitKbps)}
        </span>
      </div>

      <div className="grid grid-cols-3 sm:grid-cols-4 gap-2">
        {SPEED_LIMIT_PRESETS.map(preset => {
          const active = (limitKbps ?? null) === preset.value;
          return (
            <button
              key={preset.label}
              type="button"
              disabled={saving}
              onClick={() => applyLimit(preset.value)}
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
          value={draft}
          onChange={e => {
            setDraft(e.target.value);
            setError(null);
          }}
          onKeyDown={e => {
            if (e.key === 'Enter') applyCustom();
          }}
          placeholder="Custom cap in KB/s (leave empty for unlimited)"
          className="no-spinner flex-1 min-w-0 p-2.5 bg-charcoal border-2 border-rust/30 rounded-md text-[10px] font-mono placeholder-cream/30 focus:outline-none focus:border-olive/40 transition-all"
        />
        <button
          type="button"
          disabled={saving}
          onClick={applyCustom}
          className="text-sm underline underline-offset-3 cursor-pointer hover:text-olive w-30"
        >
          Apply
        </button>
      </div>
      {error && <p className="text-xs text-rust">{error}</p>}
    </div>
  );
}

export default memo(SpeedLimitControl);
