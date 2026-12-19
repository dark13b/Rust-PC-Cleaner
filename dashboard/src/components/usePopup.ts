import { useEffect, useId, useRef, useState, type KeyboardEvent } from 'react';

const selector = '[role="option"], [role="menuitem"]';

export function usePopup() {
  const id = useId();
  const container = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const fromEnd = useRef(false);
  const [open, setOpen] = useState(false);

  function close() {
    setOpen(false);
    trigger.current?.focus({ preventScroll: true });
  }

  useEffect(() => {
    if (!open || !container.current) return;
    const items = Array.from(container.current.querySelectorAll<HTMLElement>(selector));
    const selected = items.find(el => el.getAttribute('aria-selected') === 'true');
    (fromEnd.current ? items.at(-1) : selected ?? items[0])?.focus();
    fromEnd.current = false;
    const dismiss = (event: Event) => {
      if (!container.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener('pointerdown', dismiss);
    document.addEventListener('focusin', dismiss);
    return () => {
      document.removeEventListener('pointerdown', dismiss);
      document.removeEventListener('focusin', dismiss);
    };
  }, [open]);

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (event.nativeEvent.isComposing || trigger.current?.getAttribute('aria-disabled') === 'true') return;
    if (!open) {
      if (event.key === 'ArrowUp' || event.key === 'ArrowDown') {
        event.preventDefault();
        fromEnd.current = event.key === 'ArrowUp';
        setOpen(true);
      }
      return;
    }
    if (event.key === 'Tab' || event.key === 'Escape') {
      if (event.key === 'Escape') event.preventDefault();
      close();
      return;
    }
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
    event.preventDefault();
    const items = Array.from(event.currentTarget.querySelectorAll<HTMLElement>(selector));
    const index = items.indexOf(document.activeElement as HTMLElement);
    const step = event.key === 'ArrowDown' ? 1 : -1;
    const next = event.key === 'Home' ? 0 : event.key === 'End' ? items.length - 1 :
      (index + step + items.length) % items.length;
    items[next]?.focus();
  }

  return {
    open, close, id,
    wrapper: { ref: container, onKeyDown },
    button: {
      ref: trigger, 'aria-expanded': open, 'aria-controls': open ? id : undefined,
      onClick: () => { if (trigger.current?.getAttribute('aria-disabled') !== 'true') setOpen(v => !v); },
    },
  };
}
