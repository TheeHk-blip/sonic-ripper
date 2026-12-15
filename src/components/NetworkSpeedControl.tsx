import { useEffect, useRef, useState } from 'react';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { ArrowDown, Gauge, X } from 'lucide-react';
import { getNetworkStatus, setSpeedLimitKbps } from '../lib/api';
import {
  formatNetworkSpeed,
  formatSpeedLimitKbps,
  MAX_SPEED_LIMIT_KBPS,
  MIN_SPEED_LIMIT_KBPS,
  parseCustomSpeedLimitKbps,
  SPEED_LIMIT_PRESETS,
} from '../lib/network';
import type { NetworkStatus } from '../types';

export function NetworkSpeedControl() {
  const [status, setStatus] = useState<NetworkStatus>({
    bytesPerSec: 0,
    activeDownloads: 0,
    limitKbps: null,
  });
  const [open, setOpen] = useState(false);
  const [saving, setSaving] = useState(false);
  const [customInput, setCustomInput] = useState('');
  const [error, setError] = useState<string | null>(null);
  const containerRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    let active = true;
    let unlisten: UnlistenFn | undefined;

    getNetworkStatus()
      .then(initial => {
        if (!active) return;
        setStatus(initial);
        setCustomInput(initial.limitKbps ? String(initial.limitKbps) : '');
      })
      .catch(() => {});

    listen<NetworkStatus>('network-status', event => {
      if (!active) return;
      setStatus(event.payload);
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

  useEffect(() => {
    if (!open) return;

    const onPointerDown = (e: MouseEvent) => {
      if (containerRef.current && !containerRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false);
    };

    window.addEventListener('mousedown', onPointerDown);
    window.addEventListener('keydown', onKeyDown);
    return () => {
      window.removeEventListener('mousedown', onPointerDown);
      window.removeEventListener('keydown', onKeyDown);
    };
  }, [open]);

  const togglePopover = () => {
    setOpen(prev => {
      const next = !prev;
      if (next) {
        setCustomInput(status.limitKbps ? String(status.limitKbps) : '');
        setError(null);
      }
      return next;
    });
  };

  const applyLimit = async (limitKbps: number | null) => {
    setSaving(true);
    setError(null);
    try {
      const updated = await setSpeedLimitKbps(limitKbps);
      setCustomInput(updated.speedLimitKbps ? String(updated.speedLimitKbps) : '');
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const handleApplyCustom = () => {
    const parsed = parseCustomSpeedLimitKbps(customInput);
    if (!parsed.ok) {
      setError(parsed.error);
      return;
    }
    applyLimit(parsed.value);
  };

  const isActive = status.bytesPerSec > 0 || status.activeDownloads > 0;
  const hasCap = typeof status.limitKbps === 'number' && status.limitKbps > 0;

  return (
    <div ref={containerRef} className="relative">
      <button
        type="button"
        id="btn-network-speed-indicator"
        onClick={togglePopover}
        title={
          hasCap
            ? `Download speed: ${formatNetworkSpeed(status.bytesPerSec)} (Cap: ${formatSpeedLimitKbps(status.limitKbps)})`
            : `Download speed: ${formatNetworkSpeed(status.bytesPerSec)} (Unlimited)`
        }
        className={`flex items-center gap-1.5 px-2.5 py-1.5 rounded-sm border-2 text-sm font-mono tabular-nums transition-colors cursor-pointer ${
          open || hasCap
            ? 'bg-charcoal/90 border-gold text-cream'
            : 'bg-charcoal/80 border-olive text-cream/80 hover:border-olive'
        }`}
      >
        <ArrowDown
          className={`size-3 shrink-0 ${isActive ? 'text-gold animate-pulse' : 'text-cream/50'}`}
        />
        <span className={isActive ? 'text-gold font-semibold' : 'text-cream/80'}>
          {formatNetworkSpeed(status.bytesPerSec)}
        </span>
        {hasCap && (
          <span className="flex items-center gap-1.5 text-[13px] text-rust font-medium border-l border-cream/45 pl-1.5">
            <Gauge className="size-3 shrink-0" />
            {formatSpeedLimitKbps(status.limitKbps)}
          </span>
        )}
      </button>

      {open && (
        <div
          id="network-speed-popover"
          className="absolute right-0 mt-2 w-72 rounded-md border border-olive bg-charcoal p-3 shadow-2xl z-50 text-cream"
        >
          <div className="flex items-center justify-between gap-2 pb-2 border-b border-cream/10">
            <div className="flex flex-col">
              <span className="text-[10px] font-black uppercase tracking-wider text-gold">
                Network Speed & Cap
              </span>
              <span className="text-xs font-mono tabular-nums text-cream/80">
                ↓ {formatNetworkSpeed(status.bytesPerSec)}
                {status.activeDownloads > 0 ? ` · ${status.activeDownloads} active` : ' · Idle'}
              </span>
            </div>
            <button
              type="button"
              onClick={() => setOpen(false)}
              aria-label="Close speed menu"
              className="p-1 rounded hover:bg-white/10 text-cream/60 hover:text-cream cursor-pointer"
            >
              <X className="size-3.5" />
            </button>
          </div>

          <div className="mt-2.5">
            <div className="flex items-center justify-between text-[11px] font-medium uppercase tracking-wider text-cream/60 mb-1.5">
              <span>Bandwidth Cap</span>
              <span className="text-gold font-mono">{formatSpeedLimitKbps(status.limitKbps)}</span>
            </div>

            <div className="grid grid-cols-3 gap-1.5">
              {SPEED_LIMIT_PRESETS.map(preset => {
                const active = (status.limitKbps ?? null) === preset.value;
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
                value={customInput}
                onChange={e => {
                  setCustomInput(e.target.value);
                  setError(null);
                }}
                onKeyDown={e => {
                  if (e.key === 'Enter') handleApplyCustom();
                }}
                placeholder="e.g. 1500 (empty = unlimited)"
                className="no-spinner flex-1 min-w-0 px-2 py-1 bg-brown/60 rounded-sm text-xs font-mono text-cream placeholder-cream/30 focus:outline-none focus:border-gold"
              />
              <button
                type="button"
                disabled={saving}
                onClick={handleApplyCustom}
                className="shrink-0 px-2.5 py-1 bg-gold/80 hover:bg-gold text-charcoal rounded-sm text-[10px] font-black uppercase tracking-wider cursor-pointer disabled:opacity-40 flex items-center gap-1"
              >
                Set
              </button>
            </div>
            {error && <p className="mt-1 text-[10px] text-rust">{error}</p>}
          </div>
        </div>
      )}
    </div>
  );
}
