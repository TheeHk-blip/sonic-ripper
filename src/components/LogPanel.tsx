import { memo, useCallback, useEffect, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { ChevronDown, ChevronUp, PanelRightClose, PanelRightOpen } from 'lucide-react';
import { getRecentLogs, type RecentLogLine } from '../lib/api';
import { useVirtualizer } from '../lib/useVirtualizer';

type LogLevel = RecentLogLine['level'];

interface KeyedLogLine extends RecentLogLine {
  uid: number;
}

let nextLogUid = 1;
const withUid = (line: RecentLogLine): KeyedLogLine => ({ ...line, uid: nextLogUid++ });

const MAX_LINES = 500;
const FLUSH_INTERVAL_MS = 100;
const ESTIMATED_LOG_ROW_HEIGHT = 20;

const LEVEL_STYLES: Record<LogLevel, string> = {
  info: 'text-gold',
  warn: 'text-rust',
  error: 'text-red-400',
  proc: 'text-cream/50',
};

const LogRow = memo(function LogRow({
  line,
  index,
  measureElement,
}: {
  line: KeyedLogLine;
  index: number;
  measureElement: (el: Element | null) => void;
}) {
  return (
    <div data-index={index} ref={measureElement} className="whitespace-pre-wrap break-all">
      <span className="text-cream/30">{line.ts} </span>
      <span className={`${LEVEL_STYLES[line.level] ?? 'text-cream'} font-medium`}>
        [{line.level}]
      </span>{' '}
      <span className="text-cream/90">{line.msg}</span>
    </div>
  );
});

function trimToMax(lines: KeyedLogLine[]): KeyedLogLine[] {
  return lines.length > MAX_LINES ? lines.slice(lines.length - MAX_LINES) : lines;
}

function LogPanel() {
  const [lines, setLines] = useState<KeyedLogLine[]>([]);
  const [open, setOpen] = useState(true);
  const [autoScroll, setAutoScroll] = useState(true);
  const scrollContainerRef = useRef<HTMLDivElement | null>(null);
  const scrollRafRef = useRef<number | null>(null);
  const autoScrollRafRef = useRef<number | null>(null);
  const bufferRef = useRef<KeyedLogLine[]>([]);
  const openRef = useRef(open);
  const dirtyRef = useRef(false);

  const getLogKey = useCallback((idx: number) => lines[idx]?.uid ?? idx, [lines]);

  const { containerRef, virtualItems, paddingTop, paddingBottom, measureElement } = useVirtualizer({
    count: lines.length,
    itemHeight: ESTIMATED_LOG_ROW_HEIGHT,
    overscan: 10,
    getItemKey: getLogKey,
  });

  useEffect(() => {
    let flushTimer: ReturnType<typeof setTimeout> | null = null;
    let active = true;

    const flush = () => {
      flushTimer = null;
      if (!active || !dirtyRef.current) return;
      if (!openRef.current || document.hidden) return;
      dirtyRef.current = false;
      setLines(bufferRef.current.slice());
    };

    const scheduleFlush = () => {
      dirtyRef.current = true;
      if (!openRef.current || document.hidden) return;
      if (flushTimer === null) {
        flushTimer = setTimeout(flush, FLUSH_INTERVAL_MS);
      }
    };

    const handleVisibilityChange = () => {
      if (!document.hidden && openRef.current && dirtyRef.current) {
        flush();
      }
    };

    document.addEventListener('visibilitychange', handleVisibilityChange);

    getRecentLogs().then(recent => {
      if (!active || recent.length === 0) return;
      const existing = bufferRef.current;
      if (existing.length === 0) {
        bufferRef.current = trimToMax(recent.map(withUid));
      } else {
        const seen = new Set(existing.map(l => `${l.ts}|${l.level}|${l.msg}`));
        const older = recent.filter(l => !seen.has(`${l.ts}|${l.level}|${l.msg}`)).map(withUid);
        if (older.length === 0) return;
        bufferRef.current = trimToMax([...older, ...existing]);
      }
      scheduleFlush();
    });

    const unlisten = listen<RecentLogLine>('app-log', event => {
      if (!active) return;
      const buf = bufferRef.current;
      buf.push(withUid(event.payload));
      if (buf.length > MAX_LINES) {
        buf.splice(0, buf.length - MAX_LINES);
      }
      scheduleFlush();
    }).catch(() => undefined);

    return () => {
      active = false;
      document.removeEventListener('visibilitychange', handleVisibilityChange);
      if (flushTimer !== null) clearTimeout(flushTimer);
      if (scrollRafRef.current !== null) cancelAnimationFrame(scrollRafRef.current);
      if (autoScrollRafRef.current !== null) cancelAnimationFrame(autoScrollRafRef.current);
      unlisten.then(f => f?.());
    };
  }, []);

  useEffect(() => {
    openRef.current = open;
    if (open && dirtyRef.current && !document.hidden) {
      dirtyRef.current = false;
      setLines(bufferRef.current.slice());
    }
  }, [open]);

  useEffect(() => {
    if (!open || !autoScroll) return;
    if (autoScrollRafRef.current !== null) cancelAnimationFrame(autoScrollRafRef.current);
    autoScrollRafRef.current = requestAnimationFrame(() => {
      autoScrollRafRef.current = null;
      const el = scrollContainerRef.current;
      if (el) el.scrollTop = el.scrollHeight;
    });
  }, [lines, autoScroll, open]);

  const handleScroll = useCallback(() => {
    if (scrollRafRef.current !== null) return;
    scrollRafRef.current = requestAnimationFrame(() => {
      scrollRafRef.current = null;
      const el = scrollContainerRef.current;
      if (!el) return;
      const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
      setAutoScroll(prev => (prev === atBottom ? prev : atBottom));
    });
  }, []);

  const handleClear = useCallback(() => {
    bufferRef.current = [];
    dirtyRef.current = false;
    setLines([]);
  }, []);

  return (
    <div
      className={`flex flex-col rounded-md border border-cream/10 bg-charcoal shrink-0 min-h-0 ${
        open ? 'lg:w-100 lg:h-full h-50' : 'lg:w-10 lg:h-full'
      }`}
    >
      {!open ? (
        <>
          <button
            type="button"
            onClick={() => setOpen(true)}
            title="Show Logs"
            aria-label="Show Logs"
            className="hidden lg:flex flex-col items-center justify-start gap-3 w-full h-full py-2.5 text-cream/70 hover:text-gold transition-colors cursor-pointer"
          >
            <PanelRightOpen className="size-4 shrink-0" />
          </button>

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
              onClick={handleClear}
              className="label text-cream/40 hover:text-rust transition-colors cursor-pointer"
            >
              Clear
            </button>
          </div>

          <div
            ref={scrollContainerRef}
            onScroll={handleScroll}
            className="h-56 md:h-auto md:flex-1 min-h-0 w-full overflow-y-auto px-3 py-2 font-mono text-xs leading-relaxed"
          >
            {lines.length === 0 ? (
              <p className="text-cream/30 italic">Nothing logged yet.</p>
            ) : (
              <div ref={containerRef}>
                <div style={{ height: paddingTop, flexShrink: 0 }} />
                {virtualItems.map(index => {
                  const line = lines[index];
                  if (!line) return null;
                  return (
                    <LogRow
                      key={line.uid}
                      line={line}
                      index={index}
                      measureElement={measureElement}
                    />
                  );
                })}
                <div style={{ height: paddingBottom, flexShrink: 0 }} />
              </div>
            )}
          </div>
        </>
      )}
    </div>
  );
}

export default memo(LogPanel);
