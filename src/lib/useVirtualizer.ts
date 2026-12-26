import { useCallback, useLayoutEffect, useMemo, useRef, useState } from 'react';

/**
 * Binary search over a cumulative offset table.
 * Returns the largest row index `r` such that offsets[r] <= target
 * (i.e. the row that contains `target`, given offsets[r+1] is its end).
 */
function findRowForOffset(offsets: Float64Array, target: number): number {
  const lastRow = offsets.length - 2; // offsets has totalRows + 1 entries
  if (lastRow < 0) return 0;
  let lo = 0;
  let hi = lastRow;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (offsets[mid] <= target) {
      lo = mid;
    } else {
      hi = mid - 1;
    }
  }
  return lo;
}

type ItemKey = string | number;

export function useVirtualizer({
  count,
  itemHeight,
  overscan = 5,
  fixedHeight = false,
  getItemKey,
}: {
  count: number;
  itemHeight: number;
  overscan?: number;
  fixedHeight?: boolean;
  getItemKey?: (index: number) => ItemKey;
}) {
  const [containerNode, setContainerNode] = useState<HTMLDivElement | null>(null);
  const containerRef = useCallback((node: HTMLDivElement | null) => {
    setContainerNode(node);
  }, []);
  const [scrollOffset, setScrollOffset] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(() =>
    typeof window !== 'undefined' ? window.innerHeight : 1000
  );

  const getItemKeyRef = useRef(getItemKey);
  useLayoutEffect(() => {
    getItemKeyRef.current = getItemKey;
  }, [getItemKey]);

  useLayoutEffect(() => {
    const container = containerNode;
    if (!container) return;

    const getScrollParent = (node: HTMLElement | null): HTMLElement => {
      if (!node || node === document.body) return document.documentElement;
      const overflowY = window.getComputedStyle(node).overflowY;
      if (overflowY === 'auto' || overflowY === 'scroll' || overflowY === 'overlay') {
        return node;
      }
      return getScrollParent(node.parentElement);
    };

    const scrollEl = getScrollParent(container);
    const scrollTarget: EventTarget = scrollEl === document.documentElement ? window : scrollEl;

    const measure = () => {
      if (!container) return;
      const rect = container.getBoundingClientRect();
      const scrollParentRect =
        scrollEl === document.documentElement
          ? { top: 0, height: window.innerHeight }
          : scrollEl.getBoundingClientRect();

      // Hidden tabs (display: none) report zero rects; preserve the previous
      // visible scroll window until the tab is shown again.
      if (rect.width === 0 && rect.height === 0 && scrollParentRect.height === 0) return;

      const offsetTop = rect.top - scrollParentRect.top;
      const nextOffset = offsetTop === 0 ? 0 : -offsetTop;
      setScrollOffset(prev => (Math.abs(prev - nextOffset) < 0.5 ? prev : nextOffset));
      setViewportHeight(prev =>
        Math.abs(prev - scrollParentRect.height) < 0.5 ? prev : scrollParentRect.height
      );
    };

    let rafId: number | null = null;
    const scheduleMeasure = () => {
      if (rafId !== null) return;
      rafId = requestAnimationFrame(() => {
        rafId = null;
        measure();
      });
    };

    measure();

    scrollTarget.addEventListener('scroll', scheduleMeasure, { passive: true });
    window.addEventListener('resize', scheduleMeasure, { passive: true });

    return () => {
      if (rafId !== null) cancelAnimationFrame(rafId);
      scrollTarget.removeEventListener('scroll', scheduleMeasure);
      window.removeEventListener('resize', scheduleMeasure);
    };
  }, [containerNode]);

  const itemHeights = useRef(new Map<ItemKey, number>());
  const indexToElement = useRef(new Map<number, Element>());
  const elementToIndex = useRef(new WeakMap<Element, number>());
  const itemResizeObserver = useRef<ResizeObserver | null>(null);
  const [heightSnapshot, setHeightSnapshot] = useState(() => new Map<ItemKey, number>());

  const measureRafId = useRef<number | null>(null);
  const scheduleRecompute = useCallback(() => {
    if (fixedHeight || measureRafId.current !== null) return;
    measureRafId.current = requestAnimationFrame(() => {
      measureRafId.current = null;
      setHeightSnapshot(new Map(itemHeights.current));
    });
  }, [fixedHeight]);
  useLayoutEffect(() => {
    return () => {
      if (measureRafId.current !== null) cancelAnimationFrame(measureRafId.current);
    };
  }, []);

  const recordHeight = useCallback(
    (index: number, height: number) => {
      if (fixedHeight || height <= 0) return;
      const key = getItemKeyRef.current ? getItemKeyRef.current(index) : index;
      const rounded = Math.round(height);
      const prev = itemHeights.current.get(key);
      if (prev !== undefined && Math.abs(prev - rounded) < 2) return;
      itemHeights.current.set(key, rounded);
      scheduleRecompute();
    },
    [fixedHeight, scheduleRecompute]
  );

  // Single shared observer for the hook's lifetime — not one per row.
  useLayoutEffect(() => {
    if (fixedHeight) return;
    const observer = new ResizeObserver(entries => {
      for (const entry of entries) {
        const index = elementToIndex.current.get(entry.target);
        if (index === undefined) continue;
        const height = entry.borderBoxSize?.[0]?.blockSize ?? entry.contentRect.height;
        recordHeight(index, height);
      }
    });
    itemResizeObserver.current = observer;
    // Observe elements attached before this effect ran (initial mount).
    indexToElement.current.forEach(el => observer.observe(el));
    return () => {
      observer.disconnect();
      itemResizeObserver.current = null;
    };
  }, [fixedHeight, recordHeight]);

  const measureElement = useCallback(
    (el: Element | null) => {
      if (fixedHeight || !el) return;
      const raw = el.getAttribute('data-index');
      if (raw === null) return;
      const index = Number(raw);
      if (Number.isNaN(index)) return;

      const prevEl = indexToElement.current.get(index);
      if (prevEl !== el) {
        if (prevEl) {
          itemResizeObserver.current?.unobserve(prevEl);
          elementToIndex.current.delete(prevEl);
        }
        indexToElement.current.set(index, el);
        elementToIndex.current.set(el, index);
        itemResizeObserver.current?.observe(el);
      }
    },
    [fixedHeight]
  );

  // Detach ResizeObserver targets as soon as they leave the DOM so long
  // scrolling sessions never accumulate hundreds of observed detached nodes.
  // Keep cached row heights across temporary filter reductions so clearing a
  // search restores exact offsets without re-measuring or jumping.
  useLayoutEffect(() => {
    if (fixedHeight) return;
    if (count === 0) {
      if (itemHeights.current.size > 0) {
        itemHeights.current.clear();
        scheduleRecompute();
      }
      indexToElement.current.forEach(el => itemResizeObserver.current?.unobserve(el));
      indexToElement.current.clear();
      return;
    }

    let pruned = false;
    const getKey = getItemKeyRef.current;
    const pruneThreshold = Math.max(count * 4, 2000);
    if (!getKey && itemHeights.current.size > pruneThreshold) {
      for (const key of itemHeights.current.keys()) {
        if (typeof key === 'number' && key >= count) {
          itemHeights.current.delete(key);
          pruned = true;
        }
      }
    } else if (getKey && itemHeights.current.size > pruneThreshold) {
      const validKeys = new Set<ItemKey>();
      for (let i = 0; i < count; i++) {
        validKeys.add(getKey(i));
      }
      for (const key of itemHeights.current.keys()) {
        if (!validKeys.has(key)) {
          itemHeights.current.delete(key);
          pruned = true;
        }
      }
    }

    for (const [idx, el] of indexToElement.current.entries()) {
      if (idx >= count || !el.isConnected) {
        itemResizeObserver.current?.unobserve(el);
        elementToIndex.current.delete(el);
        indexToElement.current.delete(idx);
      }
    }
    if (pruned) {
      scheduleRecompute();
    }
  }, [fixedHeight, count, scheduleRecompute]);

  const rowOffsets = useMemo(() => {
    if (fixedHeight) return null;
    const offsets = new Float64Array(count + 1);
    for (let row = 0; row < count; row++) {
      const key = getItemKey ? getItemKey(row) : row;
      offsets[row + 1] = offsets[row] + (heightSnapshot.get(key) ?? itemHeight);
    }
    return offsets;
  }, [fixedHeight, count, itemHeight, heightSnapshot, getItemKey]);

  let startRow = 0;
  let endRow = -1;
  let paddingTop = 0;
  let paddingBottom = 0;

  if (count > 0) {
    if (fixedHeight || !rowOffsets) {
      startRow = Math.max(0, Math.floor(Math.max(0, scrollOffset) / itemHeight) - overscan);
      endRow = Math.min(
        count - 1,
        Math.floor(Math.max(0, scrollOffset + viewportHeight) / itemHeight) + overscan
      );
      paddingTop = startRow * itemHeight;
      paddingBottom = Math.max(0, (count - endRow - 1) * itemHeight);
    } else {
      startRow = Math.max(0, findRowForOffset(rowOffsets, Math.max(0, scrollOffset)) - overscan);
      endRow = Math.min(
        count - 1,
        findRowForOffset(rowOffsets, Math.max(0, scrollOffset + viewportHeight)) + overscan
      );
      paddingTop = rowOffsets[startRow];
      paddingBottom = rowOffsets[count] - rowOffsets[endRow + 1];
    }
  }

  const virtualItems = useMemo(() => {
    if (endRow < startRow) return [];
    const items: number[] = [];
    for (let i = startRow; i <= endRow; i++) {
      items.push(i);
    }
    return items;
  }, [startRow, endRow]);

  return {
    containerRef,
    virtualItems,
    paddingTop,
    paddingBottom,
    measureElement,
  };
}
