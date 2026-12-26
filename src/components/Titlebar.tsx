import { useEffect, useState } from 'react';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { type UnlistenFn } from '@tauri-apps/api/event';
import { getVersion } from '@tauri-apps/api/app';
import { Minus, Square, Copy, X, AudioLines, ArrowDownToLine } from 'lucide-react';
import { UpdateBanner } from './UpdateBanner';
import { hideToTray } from '../lib/api';
import { useAppSettings } from '../context/AppSettingsContext';

const appWindow = getCurrentWindow();

export default function TitleBar() {
  const [isMaximized, setIsMaximized] = useState(false);
  const [version, setVersion] = useState('');
  const { appSettings } = useAppSettings();
  const minimizeToTray = Boolean(appSettings?.minimizeToTray);

  useEffect(() => {
    getVersion()
      .then(setVersion)
      .catch(() => {});
  }, []);

  useEffect(() => {
    let active = true;
    let unlisten: UnlistenFn | undefined;
    let rafId: number | null = null;

    appWindow
      .isMaximized()
      .then(v => {
        if (active) setIsMaximized(v);
      })
      .catch(() => {});

    (async () => {
      try {
        const fn = await appWindow.onResized(() => {
          if (rafId !== null) return;
          rafId = requestAnimationFrame(async () => {
            rafId = null;
            if (!active) return;
            try {
              const max = await appWindow.isMaximized();
              if (active) setIsMaximized(max);
            } catch {
              // ignore
            }
          });
        });
        if (active) {
          unlisten = fn;
        } else {
          fn();
        }
      } catch {
        // ignore
      }
    })();

    return () => {
      active = false;
      if (rafId !== null) cancelAnimationFrame(rafId);
      unlisten?.();
    };
  }, []);

  const handleMinimize = () => {
    if (minimizeToTray) {
      hideToTray().catch(() => appWindow.minimize());
    } else {
      appWindow.minimize();
    }
  };

  const handleMinimizeToTray = () => {
    hideToTray().catch(() => {});
  };

  const handleMaximizeToggle = async () => {
    await appWindow.toggleMaximize();
    setIsMaximized(await appWindow.isMaximized());
  };

  const handleClose = () => appWindow.close();

  return (
    <div
      data-tauri-drag-region
      onDoubleClick={handleMaximizeToggle}
      className="flex items-center justify-between h-15 px-2.5 py-2.5 bg-brown fixed w-full z-30"
    >
      <div className="flex flex-row items-center gap-2">
        <AudioLines className="size-7 text-rust" />
        <span className="pointer-events-none font-bold font-display text-lg tracking-wider">
          Sonic Ripper
        </span>
        {version && (
          <span className="pointer-events-none text-xs opacity-60 self-end pb-1">v{version}</span>
        )}
      </div>

      <UpdateBanner />

      <div className="flex gap-1.5">
        <button
          type="button"
          id="btn-minimize-to-tray"
          aria-label="Minimize to Tray"
          title="Minimize to Tray"
          onClick={handleMinimizeToTray}
          onMouseDown={e => e.stopPropagation()}
          className="flex h-6 w-8 items-center justify-center rounded hover:bg-white/10 text-cream/80 hover:text-gold transition-colors cursor-pointer"
        >
          <ArrowDownToLine size={15} />
        </button>

        <button
          type="button"
          aria-label="Minimize"
          onClick={handleMinimize}
          onMouseDown={e => e.stopPropagation()}
          className="flex h-6 w-8 items-center justify-center rounded hover:bg-white/10 cursor-pointer"
        >
          <Minus size={16} />
        </button>

        <button
          type="button"
          aria-label={isMaximized ? 'Restore' : 'Maximize'}
          onClick={handleMaximizeToggle}
          onMouseDown={e => e.stopPropagation()}
          className="flex h-6 w-8 items-center justify-center rounded hover:bg-gold cursor-pointer"
        >
          {isMaximized ? <Copy size={14} /> : <Square size={14} />}
        </button>

        <button
          type="button"
          aria-label="Close"
          onClick={handleClose}
          onMouseDown={e => e.stopPropagation()}
          className="flex h-6 w-8 items-center justify-center rounded hover:bg-red-600 cursor-pointer"
        >
          <X size={16} />
        </button>
      </div>
    </div>
  );
}
