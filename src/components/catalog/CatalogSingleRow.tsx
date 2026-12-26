import { memo } from 'react';
import { CheckSquare, Music, Play, RefreshCw, Square } from 'lucide-react';
import type { CatalogItem } from '../../types';
import { formatStatusLabel, statusBadgeClass } from './utils';

interface CatalogSingleRowProps {
  item: CatalogItem;
  checked: boolean;
  resolvedVideoId?: string;
  isResolving: boolean;
  isPlaying: boolean;
  onToggleSelect: (kind: 'single', key: string) => void;
  onPreviewItem: (item: CatalogItem, albumName: string) => void;
}

function CatalogSingleRow({
  item,
  checked,
  resolvedVideoId,
  isResolving,
  isPlaying,
  onToggleSelect,
  onPreviewItem,
}: CatalogSingleRowProps) {
  const singleVid = item.videoId ?? resolvedVideoId ?? null;
  const canPreviewSingle = Boolean(singleVid || item.playlistId);

  return (
    <div
      className={`px-3 py-2 flex items-center gap-2 hover:bg-olive/20 transition-colors ${
        checked ? 'bg-olive/15' : ''
      }`}
    >
      <button
        type="button"
        onClick={() => onToggleSelect('single', item.key)}
        className="flex-1 min-w-0 text-left flex items-center gap-2.5 cursor-pointer"
      >
        {checked ? (
          <CheckSquare className="size-4 text-gold shrink-0" />
        ) : (
          <Square className="size-4 text-cream/40 shrink-0" />
        )}
        {item.coverUrl ? (
          <img
            src={item.coverUrl}
            alt={item.title}
            loading="lazy"
            decoding="async"
            referrerPolicy="no-referrer"
            className="size-10 rounded-sm object-cover shrink-0 bg-charcoal border border-olive/30"
          />
        ) : (
          <div className="size-10 rounded-sm shrink-0 bg-charcoal border border-olive/30 flex items-center justify-center">
            <Music className="size-4 text-cream/30" />
          </div>
        )}
        <div className="flex-1 min-w-0">
          <div className="flex items-center gap-1.5 flex-wrap">
            {item.year && <span className="text-[11px] font-mono text-gold/90">{item.year}</span>}
            <span className="text-xs font-medium truncate">{item.title}</span>
            {item.explicit && (
              <span className="text-[10px] px-1 rounded bg-charcoal border border-cream/30">E</span>
            )}
            {item.wikiMatched && (
              <span className="text-[10px] px-1 rounded bg-olive/30 text-gold">Wiki</span>
            )}
          </div>
          {item.diskLocation && (
            <p className="text-[10px] text-cream/55 truncate mt-0.5">{item.diskLocation}</p>
          )}
        </div>
      </button>
      {canPreviewSingle && (
        <button
          type="button"
          onClick={() => onPreviewItem(item, '')}
          disabled={isResolving}
          title="Preview single"
          aria-label={`Preview ${item.title}`}
          className={`p-1 rounded-sm cursor-pointer shrink-0 transition-colors disabled:opacity-50 ${
            isPlaying ? 'text-rust bg-rust/15' : 'text-cream/60 hover:text-gold hover:bg-olive/30'
          }`}
        >
          {isResolving ? (
            <RefreshCw className="size-3.5 animate-spin" />
          ) : (
            <Play className="size-3.5" />
          )}
        </button>
      )}
      <span
        className={`text-[10px] px-1.5 py-0.5 rounded-sm shrink-0 ${statusBadgeClass(item.status)}`}
      >
        {formatStatusLabel(item.status)}
      </span>
    </div>
  );
}

export default memo(CatalogSingleRow);
