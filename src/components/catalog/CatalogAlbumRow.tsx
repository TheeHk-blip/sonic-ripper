import { memo } from 'react';
import {
  CheckSquare,
  ChevronDown,
  ChevronRight,
  Disc3,
  Play,
  RefreshCw,
  Square,
} from 'lucide-react';
import type { CatalogItem } from '../../types';
import { formatStatusLabel, statusBadgeClass } from './utils';

interface CatalogAlbumRowProps {
  item: CatalogItem;
  index: number;
  checked: boolean;
  expanded: boolean;
  resolvedVideoId?: string;
  isResolving: boolean;
  activeTrackId?: string | null;
  catalogArtist: string;
  measureElement: (el: Element | null) => void;
  onToggleSelect: (kind: 'album', key: string) => void;
  onToggleExpand: (key: string) => void;
  onPreviewItem: (item: CatalogItem, albumName: string) => void;
  onPlayVideo: (
    videoId: string,
    title: string,
    trackArtist: string,
    album: string,
    year: string,
    coverUrl?: string | null
  ) => void;
}

function CatalogAlbumRow({
  item,
  index,
  checked,
  expanded,
  resolvedVideoId,
  isResolving,
  activeTrackId,
  catalogArtist,
  measureElement,
  onToggleSelect,
  onToggleExpand,
  onPreviewItem,
  onPlayVideo,
}: CatalogAlbumRowProps) {
  const hasTracks = (item.tracks?.length ?? 0) > 0;
  const albumPreviewVid =
    item.videoId ?? resolvedVideoId ?? item.tracks?.find(t => Boolean(t.videoId))?.videoId ?? null;
  const canPreviewAlbum = Boolean(albumPreviewVid || item.playlistId);
  const isAlbumPlaying = Boolean(albumPreviewVid && activeTrackId === albumPreviewVid);

  return (
    <div data-index={index} ref={measureElement}>
      <div
        className={`px-3 py-2 flex items-center gap-2 hover:bg-olive/20 transition-colors ${
          checked ? 'bg-olive/15' : ''
        }`}
      >
        <button
          type="button"
          onClick={() => onToggleSelect('album', item.key)}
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
              <Disc3 className="size-4 text-cream/30" />
            </div>
          )}
          <div className="flex-1 min-w-0">
            <div className="flex items-center gap-1.5 flex-wrap">
              {item.year && <span className="text-[11px] font-mono text-gold/90">{item.year}</span>}
              <span className="text-xs font-medium truncate">{item.title}</span>
              {item.kind === 'ep' && (
                <span className="text-[10px] px-1 rounded bg-brown border border-olive/50">EP</span>
              )}
              {item.explicit && (
                <span className="text-[10px] px-1 rounded bg-charcoal border border-cream/30">
                  E
                </span>
              )}
              {item.wikiMatched && (
                <span className="text-[10px] px-1 rounded bg-olive/30 text-gold">Wiki</span>
              )}
            </div>
            {(item.diskLocation || item.trackCount > 0) && (
              <p className="text-[10px] text-cream/55 truncate mt-0.5">
                {item.trackCount > 0
                  ? `${item.trackCount} track${item.trackCount === 1 ? '' : 's'}`
                  : ''}
                {item.trackCount > 0 && item.diskLocation ? ' · ' : ''}
                {item.diskLocation ?? ''}
              </p>
            )}
          </div>
        </button>
        {canPreviewAlbum && (
          <button
            type="button"
            onClick={() => onPreviewItem(item, item.title)}
            disabled={isResolving}
            title="Preview release"
            aria-label={`Preview ${item.title}`}
            className={`p-1 rounded-sm cursor-pointer shrink-0 transition-colors disabled:opacity-50 ${
              isAlbumPlaying
                ? 'text-rust bg-rust/15'
                : 'text-cream/60 hover:text-gold hover:bg-olive/30'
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
        {hasTracks && (
          <button
            type="button"
            onClick={() => onToggleExpand(item.key)}
            title={expanded ? 'Hide tracks' : 'Show tracks'}
            aria-label={expanded ? 'Hide tracks' : 'Show tracks'}
            className="p-1 rounded-sm text-cream/60 hover:text-gold hover:bg-olive/30 cursor-pointer shrink-0 transition-colors"
          >
            {expanded ? <ChevronDown className="size-4" /> : <ChevronRight className="size-4" />}
          </button>
        )}
      </div>
      {expanded && item.tracks && item.tracks.length > 0 && (
        <div className="px-4 pb-2.5 pt-1 pl-11 bg-charcoal/70 border-t border-olive/15 space-y-1">
          {item.tracks.map((tr, ti) => {
            const trVid = tr.videoId;
            const isTrackPlaying = Boolean(trVid && activeTrackId === trVid);
            return (
              <div
                key={`${item.key}-tr-${ti}`}
                className="flex items-center justify-between gap-2 text-[11px] text-cream/80"
              >
                <div className="flex items-center gap-1.5 min-w-0">
                  {trVid && (
                    <button
                      type="button"
                      onClick={() =>
                        onPlayVideo(
                          trVid,
                          tr.title,
                          tr.artist || catalogArtist,
                          item.title,
                          item.year,
                          item.coverUrl
                        )
                      }
                      title={`Preview ${tr.title}`}
                      aria-label={`Preview ${tr.title}`}
                      className={`p-0.5 rounded-sm cursor-pointer shrink-0 transition-colors ${
                        isTrackPlaying ? 'text-rust' : 'text-cream/55 hover:text-gold'
                      }`}
                    >
                      <Play className="size-3" />
                    </button>
                  )}
                  <span className="truncate">
                    <span className="font-mono text-cream/45 mr-1.5">
                      {String(ti + 1).padStart(2, '0')}
                    </span>
                    {tr.title}
                  </span>
                  {tr.explicit && (
                    <span className="text-[9px] px-1 rounded bg-charcoal border border-cream/30 shrink-0">
                      E
                    </span>
                  )}
                </div>
                {tr.artist && (
                  <span className="text-[10px] text-cream/50 truncate max-w-36 shrink-0">
                    {tr.artist}
                  </span>
                )}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

export default memo(CatalogAlbumRow);
