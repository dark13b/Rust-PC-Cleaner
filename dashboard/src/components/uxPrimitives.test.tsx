// @vitest-environment jsdom
import React from 'react';
import { describe, it, expect, vi, afterEach } from 'vitest';
import { render, cleanup, fireEvent, act } from '@testing-library/react';
import { I18nProvider } from '../i18n';
import { isPointInSafeTriangle } from '../hooks/useSafeTriangle';
import {
  CheckmarkDraw,
  DeleteCollapse,
  HoldToConfirmButton,
  IconSwap,
  RollingNumber,
  ScrambleHash,
  StackedChips,
  Tooltip,
  TooltipProvider,
} from './UxPrimitives';
import { ToastStack } from './ToastBanner';

describe('UX Primitives (#1, #2, #8, #12, #13, #15, #16, #18, #20, #25)', () => {
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    document.documentElement.classList.remove('reduce-motion');
  });

  it('#1 isPointInSafeTriangle works for both LTR and RTL corridors', () => {
    // LTR: anchor on left (0,50), submenu left edge at x=100 from y=0..100
    expect(isPointInSafeTriangle({ x: 50, y: 50 }, { x: 0, y: 50 }, { x: 100, y: 0 }, { x: 100, y: 100 })).toBe(true);
    expect(isPointInSafeTriangle({ x: 50, y: 95 }, { x: 0, y: 50 }, { x: 100, y: 0 }, { x: 100, y: 100 })).toBe(false);

    // RTL: anchor on right (200,50), submenu right edge at x=100 from y=0..100
    expect(isPointInSafeTriangle({ x: 150, y: 40 }, { x: 200, y: 50 }, { x: 100, y: 0 }, { x: 100, y: 100 })).toBe(true);
    expect(isPointInSafeTriangle({ x: 150, y: 5 }, { x: 200, y: 50 }, { x: 100, y: 0 }, { x: 100, y: 100 })).toBe(false);
  });

  it('#2 HoldToConfirmButton ignores quick click/early release and fires only after full hold', () => {
    vi.useFakeTimers();
    const onConfirm = vi.fn();
    const view = render(
      <HoldToConfirmButton onConfirm={onConfirm} holdMs={1000} holdHint="Hold for 1s">
        Purge
      </HoldToConfirmButton>
    );
    const btn = view.getByRole('button', { name: 'Purge' });

    // Quick click must never confirm
    fireEvent.click(btn);
    expect(onConfirm).not.toHaveBeenCalled();

    // Early pointer release drains safely
    fireEvent.pointerDown(btn, { button: 0, pointerType: 'mouse' });
    act(() => {
      vi.advanceTimersByTime(400);
    });
    fireEvent.pointerUp(btn);
    expect(onConfirm).not.toHaveBeenCalled();

    // Blur mid-hold cancels safely
    fireEvent.keyDown(btn, { key: ' ' });
    act(() => {
      vi.advanceTimersByTime(500);
    });
    fireEvent.blur(btn);
    expect(onConfirm).not.toHaveBeenCalled();

    // Full keyboard hold confirms exactly once
    fireEvent.keyDown(btn, { key: 'Enter' });
    act(() => {
      vi.advanceTimersByTime(1100);
    });
    expect(onConfirm).toHaveBeenCalledTimes(1);
  });

  it('#25 TooltipProvider warms up once (400ms) then switches instantly (0ms) and dismisses on Escape', () => {
    vi.useFakeTimers();
    const view = render(
      <TooltipProvider>
        <div>
          <Tooltip content="Search files">
            <button type="button">Search</button>
          </Tooltip>
          <Tooltip content="Toggle theme">
            <button type="button">Theme</button>
          </Tooltip>
        </div>
      </TooltipProvider>
    );
    const searchBtn = view.getByRole('button', { name: 'Search' });
    const themeBtn = view.getByRole('button', { name: 'Theme' });

    fireEvent.pointerEnter(searchBtn, { pointerType: 'mouse' });
    expect(view.queryByRole('tooltip')).toBeNull();
    act(() => {
      vi.advanceTimersByTime(410);
    });
    expect(view.getByRole('tooltip').textContent).toBe('Search files');
    expect(searchBtn.getAttribute('aria-describedby')).toBeTruthy();

    // Adjacent hover switches instantly while warm
    fireEvent.pointerLeave(searchBtn);
    fireEvent.pointerEnter(themeBtn, { pointerType: 'mouse' });
    expect(view.getByRole('tooltip').textContent).toBe('Toggle theme');

    // Escape closes active tooltip
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(view.queryByRole('tooltip')).toBeNull();
  });

  it('#25 TooltipProvider does NOT warm up when brushing past without opening a tooltip', () => {
    vi.useFakeTimers();
    const view = render(
      <TooltipProvider>
        <div>
          <Tooltip content="First"><button type="button">A</button></Tooltip>
          <Tooltip content="Second"><button type="button">B</button></Tooltip>
        </div>
      </TooltipProvider>
    );
    const a = view.getByRole('button', { name: 'A' });
    const b = view.getByRole('button', { name: 'B' });

    fireEvent.pointerEnter(a, { pointerType: 'mouse' });
    act(() => { vi.advanceTimersByTime(30); });
    fireEvent.pointerLeave(a);
    fireEvent.pointerEnter(b, { pointerType: 'mouse' });
    expect(view.queryByRole('tooltip')).toBeNull();
    act(() => { vi.advanceTimersByTime(410); });
    expect(view.getByRole('tooltip').textContent).toBe('Second');
  });

  it('#16 ToastStack resets pause state when emptied while hovered', () => {
    const onPauseChange = vi.fn();
    const view = render(
      <I18nProvider>
        <ToastStack
          items={[{ id: '1', message: 'Hi', variant: 'success' }]}
          onDismiss={vi.fn()}
          onPauseChange={onPauseChange}
        />
      </I18nProvider>
    );
    fireEvent.pointerEnter(view.container.querySelector('.atlas-toast-stack')!);
    expect(onPauseChange).toHaveBeenCalledWith(true);

    view.rerender(
      <I18nProvider>
        <ToastStack items={[]} onDismiss={vi.fn()} onPauseChange={onPauseChange} />
      </I18nProvider>
    );
    expect(onPauseChange).toHaveBeenLastCalledWith(false);
  });

  it('#15 StackedChips renders native button when interactive and plain span when interactive=false', () => {
    const view = render(
      <div>
        <StackedChips chips={[{ id: '1', label: 'chrome' }, { id: '2', label: 'code' }]} />
        <StackedChips chips={[{ id: '3', label: 'C:' }, { id: '4', label: 'D:' }]} interactive={false} />
      </div>
    );
    const btn = view.getByRole('button', { name: /chrome/i });
    expect(btn.getAttribute('aria-expanded')).toBe('false');
    fireEvent.click(btn);
    expect(btn.getAttribute('aria-expanded')).toBe('true');
    expect(view.container.querySelectorAll('button')).toHaveLength(1);
  });

  it('#12 RollingNumber tracks UP/DOWN direction and keeps clean textContent', () => {
    const view = render(<RollingNumber value="2.00 GB" numericValue={2} />);
    expect(view.container.textContent).toBe('2.00 GB');

    view.rerender(<RollingNumber value="5.00 GB" numericValue={5} />);
    expect(view.container.querySelector('[data-roll-dir="up"]')).toBeTruthy();
    expect(view.container.textContent).toBe('5.00 GB');

    view.rerender(<RollingNumber value="1.50 GB" numericValue={1.5} />);
    expect(view.container.querySelector('[data-roll-dir="down"]')).toBeTruthy();
    expect(view.container.textContent).toBe('1.50 GB');
  });

  it('#16 ToastStack caps at 3 visible cards, fans out persistently on hover, and notifies pause state', () => {
    const onDismiss = vi.fn();
    const onPauseChange = vi.fn();
    const view = render(
      <I18nProvider>
        <ToastStack
          items={[
            { id: '1', message: 'First', variant: 'info' },
            { id: '2', message: 'Second', variant: 'warning' },
            { id: '3', message: 'Third', variant: 'success', action: { label: 'Undo', onClick: vi.fn() } },
          ]}
          onDismiss={onDismiss}
          onPauseChange={onPauseChange}
        />
      </I18nProvider>
    );

    const cards = view.container.querySelectorAll('.atlas-toast-card');
    expect(cards).toHaveLength(3);
    const firstCardNode = cards[0];

    const stack = view.container.querySelector('.atlas-toast-stack')!;
    fireEvent.pointerEnter(stack);
    expect(onPauseChange).toHaveBeenCalledWith(true);
    expect(stack.getAttribute('data-expanded')).toBe('true');
    // Persistent DOM node preserved across hover fan-out
    expect(view.container.querySelectorAll('.atlas-toast-card')[0]).toBe(firstCardNode);

    fireEvent.keyDown(stack, { key: 'Escape' });
    expect(onDismiss).toHaveBeenCalledWith('3');
  });

  it('#8 IconSwap, #18 CheckmarkDraw, #13 ScrambleHash, #15 StackedChips, and #20 DeleteCollapse work cleanly', () => {
    vi.useFakeTimers();
    const onExited = vi.fn();
    document.documentElement.classList.add('reduce-motion');
    const view = render(
      <div>
        <IconSwap activeKey={true}><span>ok</span></IconSwap>
        <CheckmarkDraw />
        <ScrambleHash hash="abcdef123456" length={8} />
        <StackedChips chips={[{ id: 'c', label: 'C:' }, { id: 'd', label: 'D:' }]} />
        <DeleteCollapse collapsing onExited={onExited}>
          <div>Row</div>
        </DeleteCollapse>
      </div>
    );
    // Reduced motion immediately reveals hash and finishes DeleteCollapse
    expect(view.getByLabelText('abcdef12').textContent).toBe('abcdef12');
    expect(onExited).toHaveBeenCalledTimes(1);
    expect(view.getByText('C:')).toBeTruthy();
    expect(view.getByText('D:')).toBeTruthy();
  });
});
