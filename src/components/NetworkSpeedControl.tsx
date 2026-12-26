import { useEffect, useRef, useState } from 'react';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { ArrowDown, Gauge, X } from 'lucide-react';
import { getNetworkStatus } from '../lib/api';
import { formatNetworkSpeed, formatSpeedLimitKbps } from '../lib/network';
import type { NetworkStatus } from '../types';
import SpeedLimitControl from './settings/SpeedLimitControl';

export function NetworkSpeedControl() {
  const [status, setStatus] = useState<NetworkStatus>({
    bytesPerSec: 0,
    activeDownloads: 0,
    limitKbps: null,
  });
  const [open, setOpen] = useState(false);
  const containerRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    let active = true;
    let unlisten: UnlistenFn | undefined;

    getNetworkStatus()
      .then(initial => {
        if (active) setStatus(initial);
      })
      .catch(() => {});

    listen<NetworkStatus>('network-status', event => {
      if (active) setStatus(event.payload);
    })
      .then(fn => {
        if (active) unlisten = fn;
        else fn();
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

  const isActive = status.bytesPerSec > 0 || status.activeDownloads > 0;
  const hasCap = typeof status.limitKbps === 'number' && status.limitKbps > 0;

  return (
    <div ref={containerRef} className="relative">
      <button
        type="button"
        id="btn-network-speed-indicator"
        onClick={() => setOpen(prev => !prev)}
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
                Network Speed &amp; Cap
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

          <SpeedLimitControl variant="popover" currentLimitKbps={status.limitKbps} />
        </div>
      )}
    </div>
  );
}
