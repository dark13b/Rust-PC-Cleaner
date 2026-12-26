import React, { useId, useLayoutEffect, useRef } from 'react';
import type { LucideIcon } from 'lucide-react';
import { useI18n } from '../i18n';

type Tab<T> = { id: T; label: string; icon?: LucideIcon };

export function ViewTabs<T extends string>({ label, items, value, onChange, children }: {
  label: string;
  items: Tab<T>[];
  value: T;
  onChange: (id: T) => void;
  children: React.ReactNode;
}) {
  const prefix = useId();
  const { dir } = useI18n();

  const bar = useRef<HTMLDivElement>(null);
  const pill = useRef<HTMLSpanElement>(null);
  const previous = useRef(value);
  useLayoutEffect(() => {
    const group = bar.current;
    const marker = pill.current;
    if (!group || !marker) return;
    const tabs = Array.from(group.querySelectorAll<HTMLButtonElement>('[role="tab"]'));
    const active = tabs.find(tab => tab.getAttribute('aria-selected') === 'true');
    if (!active) return;

    const move = (tab: HTMLButtonElement, animate: boolean) => {
      const top = Math.max(0, tab.offsetTop + tab.offsetHeight - 2) + 'px';
      const tx = 'translateX(' + tab.offsetLeft + 'px)';
      const width = tab.offsetWidth + 'px';
      if (marker.style.transform === tx && marker.style.width === width &&
          marker.style.top === top && marker.style.height === '2px') return;
      const snap = !animate || marker.style.top !== top;
      if (snap) marker.style.transition = 'none';
      marker.style.top = top;
      marker.style.height = '2px';
      marker.style.width = width;
      marker.style.transform = tx;
      if (snap) {
        void marker.offsetWidth;
        marker.style.transition = '';
      }
    };
    move(active, previous.current !== value);
    previous.current = value;
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(() => move(active, false));
    observer.observe(group);
    tabs.forEach(tab => observer.observe(tab));
    return () => observer.disconnect();
  }, [value, dir]);

  function navigate(event: React.KeyboardEvent<HTMLDivElement>) {
    const keys = ['Home', 'End', 'ArrowLeft', 'ArrowRight'];
    if (!keys.includes(event.key)) return;
    const index = items.findIndex(item => item.id === value);
    const step = (event.key === 'ArrowRight') === (dir === 'ltr') ? 1 : -1;
    const next = event.key === 'Home' ? 0 : event.key === 'End' ? items.length - 1 :
      (index + step + items.length) % items.length;
    event.preventDefault();
    event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="tab"]')[next].focus();
    onChange(items[next].id);
  }

  return (
    <>
      <div ref={bar} role="tablist" className="view-tabs t-tabs" onKeyDown={navigate} aria-label={label}>
        <span ref={pill} className="t-tabs-pill" aria-hidden="true" />
        {items.map(({ id, label: title, icon: Icon }) => (
          <button key={id} type="button" role="tab" className="t-tab" id={prefix + id} aria-selected={id === value}
            aria-controls={prefix + 'panel'} tabIndex={id === value ? 0 : -1} onClick={() => onChange(id)}>
            {Icon && <Icon className="size-4" aria-hidden="true" />}
            <span>{title}</span>
          </button>
        ))}
      </div>
      <div key={value} id={prefix + 'panel'} role="tabpanel" tabIndex={0}
        aria-labelledby={prefix + value} className="view-panel space-y-4">
        {children}
      </div>
    </>
  );
}
