import React, { useLayoutEffect, useRef } from 'react';
import { useI18n } from '../i18n';

/**
 * Measures the active button inside a horizontal segmented control or mode toggle
 * and glides a single GPU-friendly pill indicator cleanly in both LTR and RTL.
 */
export function useSlidingPill(
  containerRef: React.RefObject<HTMLElement | null>,
  pillRef: React.RefObject<HTMLElement | null>,
  selector: string,
  activeKey: string | boolean | number
) {
  const { dir } = useI18n();
  const prevKey = useRef(activeKey);

  useLayoutEffect(() => {
    const group = containerRef.current;
    const marker = pillRef.current;
    if (!group || !marker) return;

    const move = (animate: boolean) => {
      const active = group.querySelector<HTMLElement>(selector);
      if (!active) {
        marker.style.opacity = '0';
        return;
      }
      // Batch DOM reads before writes.
      const left = active.offsetLeft;
      const top = active.offsetTop;
      const width = active.offsetWidth;
      const height = active.offsetHeight;
      if (width === 0 || height === 0) return;

      const tx = `translate3d(${left}px, ${top}px, 0)`;
      if (
        marker.style.transform === tx &&
        marker.style.width === `${width}px` &&
        marker.style.height === `${height}px` &&
        marker.style.opacity === '1'
      ) {
        return;
      }

      if (!animate) marker.style.transition = 'none';
      marker.style.opacity = '1';
      marker.style.width = `${width}px`;
      marker.style.height = `${height}px`;
      marker.style.transform = tx;
      if (!animate) {
        void marker.offsetWidth;
        marker.style.transition = '';
      }
    };

    const changed = prevKey.current !== activeKey;
    prevKey.current = activeKey;
    move(changed);

    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(() => move(false));
    observer.observe(group);
    return () => observer.disconnect();
  }, [containerRef, pillRef, selector, activeKey, dir]);
}

/**
 * Tracks vertical active-nav indicator glide inside the sidebar `<nav>`.
 */
export function useVerticalNavIndicator(
  navRef: React.RefObject<HTMLElement | null>,
  pillRef: React.RefObject<HTMLElement | null>,
  activeKey: string
) {
  const prevKey = useRef(activeKey);

  useLayoutEffect(() => {
    const nav = navRef.current;
    const marker = pillRef.current;
    if (!nav || !marker) return;

    const move = (animate: boolean) => {
      const active = nav.querySelector<HTMLElement>('[aria-current="page"]');
      if (!active) {
        marker.style.opacity = '0';
        return;
      }
      const navRect = nav.getBoundingClientRect();
      const itemRect = active.getBoundingClientRect();
      const top = itemRect.top - navRect.top + nav.scrollTop;
      const height = itemRect.height;
      if (height === 0) return;

      const ty = `translate3d(0, ${top + 6}px, 0)`;
      const h = `${Math.max(16, height - 12)}px`;
      if (!animate) marker.style.transition = 'none';
      marker.style.opacity = '1';
      marker.style.height = h;
      marker.style.transform = ty;
      if (!animate) {
        void marker.offsetWidth;
        marker.style.transition = '';
      }
    };

    const changed = prevKey.current !== activeKey;
    prevKey.current = activeKey;
    move(changed);

    if (typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(() => move(false));
    ro.observe(nav);
    return () => ro.disconnect();
  }, [navRef, pillRef, activeKey]);
}
