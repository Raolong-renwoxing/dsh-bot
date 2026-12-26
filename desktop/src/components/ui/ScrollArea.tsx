import {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useRef,
  useState,
  type ComponentPropsWithoutRef,
  type PointerEvent as ReactPointerEvent,
  type UIEvent,
} from "react";
import { cn } from "@/lib/utils";

interface ScrollAreaProps extends ComponentPropsWithoutRef<"div"> {
  viewportClassName?: string;
  showTopShadow?: boolean;
  showBottomShadow?: boolean;
  railOffsetTop?: string;
  railOffsetBottom?: string;
}

interface ThumbMetrics {
  scrollable: boolean;
  thumbHeight: number;
  thumbTop: number;
  percent: number;
  canScrollUp: boolean;
  canScrollDown: boolean;
}

const INITIAL_METRICS: ThumbMetrics = {
  scrollable: false,
  thumbHeight: 0,
  thumbTop: 0,
  percent: 0,
  canScrollUp: false,
  canScrollDown: false,
};

const MIN_THUMB_HEIGHT = 28;
const RAIL_INSET = 6;

export const ScrollArea = forwardRef<HTMLDivElement, ScrollAreaProps>(function ScrollArea(
  {
    className,
    viewportClassName,
    showTopShadow = false,
    showBottomShadow = false,
    railOffsetTop,
    railOffsetBottom,
    children,
    onScroll,
    ...rest
  },
  forwardedRef
) {
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const railRef = useRef<HTMLDivElement | null>(null);
  const hideTimerRef = useRef<number | null>(null);
  const rafRef = useRef<number | null>(null);
  const dragRef = useRef<{
    pointerId: number;
    startY: number;
    startScrollTop: number;
    maxScroll: number;
    maxThumbTop: number;
  } | null>(null);

  const [metrics, setMetrics] = useState<ThumbMetrics>(INITIAL_METRICS);
  const [scrolling, setScrolling] = useState(false);
  const [hovered, setHovered] = useState(false);
  const [railHovered, setRailHovered] = useState(false);
  const [dragging, setDragging] = useState(false);

  useImperativeHandle(forwardedRef, () => viewportRef.current as HTMLDivElement, []);

  const measure = useCallback(() => {
    const el = viewportRef.current;
    if (!el) return;
    const { scrollTop, scrollHeight, clientHeight } = el;
    const maxScroll = Math.max(0, scrollHeight - clientHeight);
    if (maxScroll <= 1 || clientHeight <= 0) {
      setMetrics((prev) => (prev.scrollable ? INITIAL_METRICS : prev));
      return;
    }

    const railHeight = railRef.current?.clientHeight || Math.max(0, clientHeight - RAIL_INSET * 2);
    const trackHeight = Math.max(MIN_THUMB_HEIGHT, railHeight);
    const ratio = clientHeight / scrollHeight;
    const thumbHeight = Math.max(MIN_THUMB_HEIGHT, Math.min(trackHeight, Math.round(trackHeight * ratio)));
    const maxThumbTop = Math.max(0, trackHeight - thumbHeight);
    const progress = Math.min(1, Math.max(0, scrollTop / maxScroll));
    const thumbTop = progress * maxThumbTop;

    setMetrics({
      scrollable: true,
      thumbHeight,
      thumbTop,
      percent: Math.round(progress * 100),
      canScrollUp: scrollTop > 4,
      canScrollDown: scrollTop < maxScroll - 4,
    });
  }, []);

  const scheduleMeasure = useCallback(() => {
    if (rafRef.current !== null) return;
    rafRef.current = window.requestAnimationFrame(() => {
      rafRef.current = null;
      measure();
    });
  }, [measure]);

  const bumpScrollVisibility = useCallback(() => {
    setScrolling(true);
    if (hideTimerRef.current !== null) {
      window.clearTimeout(hideTimerRef.current);
    }
    hideTimerRef.current = window.setTimeout(() => {
      hideTimerRef.current = null;
      setScrolling(false);
    }, 900);
  }, []);

  useEffect(() => {
    const el = viewportRef.current;
    if (!el) return;
    measure();

    const ro = new ResizeObserver(() => scheduleMeasure());
    ro.observe(el);
    if (el.firstElementChild) {
      ro.observe(el.firstElementChild);
    }

    const mo = new MutationObserver(() => scheduleMeasure());
    mo.observe(el, { childList: true, subtree: true, characterData: true });

    return () => {
      ro.disconnect();
      mo.disconnect();
      if (rafRef.current !== null) window.cancelAnimationFrame(rafRef.current);
      if (hideTimerRef.current !== null) window.clearTimeout(hideTimerRef.current);
    };
  }, [measure, scheduleMeasure]);

  const handleViewportScroll = (e: UIEvent<HTMLDivElement>) => {
    scheduleMeasure();
    bumpScrollVisibility();
    onScroll?.(e);
  };

  const handleThumbPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    e.stopPropagation();
    const el = viewportRef.current;
    const rail = railRef.current;
    if (!el || !rail) return;

    const maxScroll = Math.max(0, el.scrollHeight - el.clientHeight);
    const maxThumbTop = Math.max(1, rail.clientHeight - metrics.thumbHeight);

    dragRef.current = {
      pointerId: e.pointerId,
      startY: e.clientY,
      startScrollTop: el.scrollTop,
      maxScroll,
      maxThumbTop,
    };
    setDragging(true);
    e.currentTarget.setPointerCapture(e.pointerId);
  };

  const handleThumbPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    const el = viewportRef.current;
    if (!drag || !el || drag.pointerId !== e.pointerId) return;

    const deltaY = e.clientY - drag.startY;
    const deltaScroll = (deltaY / drag.maxThumbTop) * drag.maxScroll;
    el.scrollTop = Math.min(drag.maxScroll, Math.max(0, drag.startScrollTop + deltaScroll));
    scheduleMeasure();
  };

  const handleThumbPointerUp = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (dragRef.current?.pointerId === e.pointerId) {
      dragRef.current = null;
      setDragging(false);
      if (e.currentTarget.hasPointerCapture(e.pointerId)) {
        e.currentTarget.releasePointerCapture(e.pointerId);
      }
      bumpScrollVisibility();
    }
  };

  const handleRailPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.target !== e.currentTarget) return;
    const el = viewportRef.current;
    const rail = railRef.current;
    if (!el || !rail) return;

    const rect = rail.getBoundingClientRect();
    const clickY = e.clientY - rect.top - metrics.thumbHeight / 2;
    const maxThumbTop = Math.max(1, rect.height - metrics.thumbHeight);
    const ratio = Math.min(1, Math.max(0, clickY / maxThumbTop));
    const maxScroll = Math.max(0, el.scrollHeight - el.clientHeight);
    el.scrollTo({ top: ratio * maxScroll, behavior: "smooth" });
    bumpScrollVisibility();
  };

  const visible = metrics.scrollable && (scrolling || hovered || railHovered || dragging);

  return (
    <div
      className={cn("chaobot-scroll-root relative flex min-h-0 flex-1 flex-col overflow-hidden", className)}
      onPointerEnter={() => {
        setHovered(true);
        scheduleMeasure();
      }}
      onPointerLeave={() => setHovered(false)}
    >
      <div
        ref={viewportRef}
        onScroll={handleViewportScroll}
        className={cn("chaobot-scroll-viewport min-h-0 flex-1 overflow-y-auto", viewportClassName)}
        {...rest}
      >
        {children}
      </div>

      {showTopShadow && (
        <div
          aria-hidden="true"
          className={cn(
            "chaobot-scroll-shadow-top pointer-events-none absolute inset-x-0 top-0 z-10 h-4 transition-opacity duration-200",
            metrics.canScrollUp ? "opacity-100" : "opacity-0"
          )}
        />
      )}

      {showBottomShadow && (
        <div
          aria-hidden="true"
          className={cn(
            "chaobot-scroll-shadow-bottom pointer-events-none absolute inset-x-0 bottom-0 z-10 h-5 transition-opacity duration-200",
            metrics.canScrollDown ? "opacity-100" : "opacity-0"
          )}
        />
      )}

      {metrics.scrollable && (
        <div
          ref={railRef}
          role="scrollbar"
          aria-orientation="vertical"
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={metrics.percent}
          data-visible={visible ? "true" : "false"}
          data-active={railHovered || dragging ? "true" : "false"}
          onPointerEnter={() => setRailHovered(true)}
          onPointerLeave={() => setRailHovered(false)}
          onPointerDown={handleRailPointerDown}
          className="chaobot-scroll-rail"
          style={{
            top: railOffsetTop ?? `${RAIL_INSET}px`,
            bottom: railOffsetBottom ?? `${RAIL_INSET}px`,
          }}
        >
          <div
            className="chaobot-scroll-thumb"
            onPointerDown={handleThumbPointerDown}
            onPointerMove={handleThumbPointerMove}
            onPointerUp={handleThumbPointerUp}
            onPointerCancel={handleThumbPointerUp}
            style={{
              height: `${metrics.thumbHeight}px`,
              transform: `translate3d(0, ${metrics.thumbTop}px, 0)`,
            }}
          />
        </div>
      )}
    </div>
  );
});
