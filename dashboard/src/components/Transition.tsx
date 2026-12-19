import React, { useLayoutEffect, useRef } from 'react';
import { AnimatePresence, usePresence } from 'framer-motion';

type Props = {
  duration: '--modal-close-dur' | '--dropdown-close-dur' | '--toast-close' | '--panel-close-dur';
  children: (state: 'is-open' | 'is-closing') => React.ReactNode;
};

// Framer retains the previous render while CSS plays the exit. A closing
// layer immediately drops out of keyboard, accessibility and pointer input.
function Layer({ duration, children }: Props) {
  const [present, done] = usePresence();
  const wrapper = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (wrapper.current) wrapper.current.inert = !present;
    if (present || !done) return;
    const root = document.documentElement;
    const reduced = root.classList.contains('reduce-motion') || window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
    const ms = parseFloat(getComputedStyle(root).getPropertyValue(duration));
    if (reduced || !ms) {
      done();
      return;
    }
    const timer = window.setTimeout(done, ms);
    return () => window.clearTimeout(timer);
  }, [present, done, duration]);

  return (
    <div ref={wrapper} className="contents" aria-hidden={!present || undefined}>
      {children(present ? 'is-open' : 'is-closing')}
    </div>
  );
}

export function Transition({ show, ...props }: Props & { show: boolean }) {
  return <AnimatePresence>{show && <Layer {...props} />}</AnimatePresence>;
}
