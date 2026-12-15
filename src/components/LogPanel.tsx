import { useEffect, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { ChevronDown, ChevronUp, PanelRightClose, PanelRightOpen } from 'lucide-react';

type LogLevel = 'info' | 'warn' | 'error' | 'proc';

interface LogLine {
  level: LogLevel;
  msg: string;
  ts: string;
}

const MAX_LINES = 500;

const LEVEL_STYLES: Record<LogLevel, string> = {
  info: 'text-gold',
  warn: 'text-rust',
  error: 'text-red-400',
  proc: 'text-cream/50',
};

function LogPanel() {
  const [lines, setLines] = useState<LogLine[]>([]);
  const [open, setOpen] = useState(true);
  const [autoScroll, setAutoScroll] = useState(true);
  const bottomRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const pending: LogLine[] = [];
    let rafId: number | null = null;
    let active = true;

    const flush = () => {
      rafId = null;
      if (!active || pending.length === 0) return;
      const batch = pending.splice(0, pending.length);
      setLines(prev => {
        const combined = prev.length === 0 ? batch : [...prev, ...batch];
        return combined.length > MAX_LINES ? combined.slice(combined.length - MAX_LINES) : combined;
      });
    };

    const unlisten = listen<LogLine>('app-log', event => {
      if (!active) return;
      pending.push(event.payload);
      if (rafId === null) {
        rafId = requestAnimationFrame(flush);
      }
    }).catch(() => undefined);

    return () => {
      active = false;
      if (rafId !== null) cancelAnimationFrame(rafId);
      unlisten.then(f => f?.());
    };
  }, []);

  useEffect(() => {
    if (open && autoScroll) {
      bottomRef.current?.scrollIntoView({ behavior: 'auto' });
    }
  }, [lines, autoScroll, open]);

  const handleScroll = (e: React.UIEvent<HTMLDivElement>) => {
    const el = e.currentTarget;
    const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
    setAutoScroll(prev => (prev === atBottom ? prev : atBottom));
  };

  return (
    <div
      className={`flex flex-col rounded-md border border-cream/10 bg-charcoal shrink-0 min-h-0 transition-[width] duration-200 ${
        open ? 'lg:w-100 lg:h-full h-50' : 'lg:w-10 lg:h-full'
      }`}
    >
      {!open ? (
        <>
          {/* Compact vertical sidebar rail on md+ screens */}
          <button
            type="button"
            onClick={() => setOpen(true)}
            title="Show Logs"
            aria-label="Show Logs"
            className="hidden lg:flex flex-col items-center justify-start gap-3 w-full h-full py-2.5 text-cream/70 hover:text-gold transition-colors cursor-pointer"
          >
            <PanelRightOpen className="size-4 shrink-0" />
          </button>

          {/* Horizontal collapsed header bar on smaller screens */}
          <div className="flex lg:hidden items-center justify-between px-3 py-2 shrink-0">
            <button
              type="button"
              onClick={() => setOpen(true)}
              className="label text-cream/70 hover:text-cream transition-colors cursor-pointer flex items-center gap-1.5"
            >
              <ChevronUp className="size-3.5" />
              <span>Open Logs</span>
            </button>
          </div>
        </>
      ) : (
        <>
          <div className="flex items-center justify-between border-b border-cream/10 px-3 py-2 shrink-0">
            <button
              type="button"
              onClick={() => setOpen(false)}
              title="Collapse Logs"
              className="label text-cream/70 hover:text-cream transition-colors cursor-pointer flex items-center gap-1.5"
            >
              <PanelRightClose className="hidden md:inline size-3.5" />
              <ChevronDown className="md:hidden size-3.5" />
              <span>Collapse Logs</span>
            </button>
            <button
              type="button"
              onClick={() => setLines([])}
              className="label text-cream/40 hover:text-rust transition-colors cursor-pointer"
            >
              Clear
            </button>
          </div>

          <div
            onScroll={handleScroll}
            className="h-56 md:h-auto md:flex-1 min-h-0 w-full overflow-y-auto px-3 py-2 font-mono text-xs leading-relaxed"
          >
            {lines.length === 0 ? (
              <p className="text-cream/30 italic">Nothing logged yet.</p>
            ) : (
              lines.map((line, i) => (
                <div key={i} className="whitespace-pre-wrap break-all">
                  <span className="text-cream/30">{line.ts} </span>
                  <span className={`${LEVEL_STYLES[line.level] ?? 'text-cream'} font-medium`}>
                    [{line.level}]
                  </span>{' '}
                  <span className="text-cream/90">{line.msg}</span>
                </div>
              ))
            )}
            <div ref={bottomRef} />
          </div>
        </>
      )}
    </div>
  );
}

export default LogPanel;
