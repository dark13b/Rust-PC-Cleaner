import React, { useEffect, useRef, useState } from 'react';
import { motion, AnimatePresence, useMotionValue, useSpring, useTransform, animate } from 'framer-motion';
import {
  Sparkles, Search, Command, Volume2, VolumeX, Orbit, ArrowRight, Zap,
  LayoutDashboard, HardDrive, Copy, FolderGit2, Gauge, Trash2, CheckCircle2,
} from 'lucide-react';
import { Lang, PageId, fmtGB } from '../types';
import {
  SUPPORTED_LANGUAGES, getNavGroupLabel, getNavLabel, useI18n,
} from '../i18n';

/* ==================== 1. TACTILE WEB AUDIO SYNTH ==================== */
let audioCtx: AudioContext | null = null;
let soundEnabled = true;

export function setSoundEnabled(v: boolean) {
  soundEnabled = v;
}

export function playSpellSound(kind: 'click' | 'pop' | 'chime' | 'whoosh') {
  if (!soundEnabled) return;
  try {
    if (!audioCtx) {
      const Ctx = window.AudioContext || (window as any).webkitAudioContext;
      if (!Ctx) return;
      audioCtx = new Ctx();
    }
    if (audioCtx.state === 'suspended') audioCtx.resume();
    const now = audioCtx.currentTime;
    const osc = audioCtx.createOscillator();
    const gain = audioCtx.createGain();
    osc.connect(gain);
    gain.connect(audioCtx.destination);

    if (kind === 'click') {
      osc.type = 'sine';
      osc.frequency.setValueAtTime(520, now);
      osc.frequency.exponentialRampToValueAtTime(280, now + 0.045);
      gain.gain.setValueAtTime(0.035, now);
      gain.gain.exponentialRampToValueAtTime(0.0001, now + 0.05);
      osc.start(now);
      osc.stop(now + 0.055);
    } else if (kind === 'pop') {
      osc.type = 'triangle';
      osc.frequency.setValueAtTime(340, now);
      osc.frequency.exponentialRampToValueAtTime(680, now + 0.07);
      gain.gain.setValueAtTime(0.045, now);
      gain.gain.exponentialRampToValueAtTime(0.0001, now + 0.08);
      osc.start(now);
      osc.stop(now + 0.085);
    } else if (kind === 'chime') {
      [523.25, 659.25, 783.99, 1046.5].forEach((freq, i) => {
        if (!audioCtx) return;
        const o = audioCtx.createOscillator();
        const g = audioCtx.createGain();
        o.type = 'sine';
        o.frequency.setValueAtTime(freq, now + i * 0.06);
        g.gain.setValueAtTime(0.035, now + i * 0.06);
        g.gain.exponentialRampToValueAtTime(0.0001, now + i * 0.06 + 0.35);
        o.connect(g);
        g.connect(audioCtx.destination);
        o.start(now + i * 0.06);
        o.stop(now + i * 0.06 + 0.38);
      });
    } else {
      osc.type = 'sine';
      osc.frequency.setValueAtTime(220, now);
      osc.frequency.exponentialRampToValueAtTime(440, now + 0.12);
      gain.gain.setValueAtTime(0.025, now);
      gain.gain.exponentialRampToValueAtTime(0.0001, now + 0.13);
      osc.start(now);
      osc.stop(now + 0.14);
    }
  } catch {
    // ignore audio autoplay restrictions
  }
}

/* ==================== 2. CONFETTI PARTICLE BURST ==================== */
export function fireConfettiBurst() {
  if (typeof window !== 'undefined') {
    const osReduced =
      typeof window.matchMedia === 'function' &&
      window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    const userReduced = document.documentElement.classList.contains('reduce-motion');
    if (osReduced || userReduced) return;
  }
  playSpellSound('chime');
  const canvas = document.createElement('canvas');
  canvas.style.cssText = 'position:fixed;inset:0;pointer-events:none;z-index:9999;width:100vw;height:100vh;';
  canvas.width = window.innerWidth;
  canvas.height = window.innerHeight;
  document.body.appendChild(canvas);
  const ctx = canvas.getContext('2d');
  if (!ctx) {
    canvas.remove();
    return;
  }
  const colors = ['#3B82F6', '#7C3AED', '#F43F5E', '#F59E0B', '#0EA5E9', '#8B5CF6'];
  const particles = Array.from({ length: 75 }, () => {
    const angle = -Math.PI / 2 + (Math.random() - 0.5) * 1.4;
    const speed = 7 + Math.random() * 11;
    return {
      x: canvas.width / 2 + (Math.random() - 0.5) * 140,
      y: canvas.height * 0.55,
      vx: Math.cos(angle) * speed,
      vy: Math.sin(angle) * speed - 3,
      size: 5 + Math.random() * 6,
      rot: Math.random() * Math.PI * 2,
      vrot: (Math.random() - 0.5) * 0.25,
      color: colors[Math.floor(Math.random() * colors.length)],
      alpha: 1,
    };
  });
  let frame = 0;
  const tick = () => {
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    let alive = false;
    particles.forEach((p) => {
      p.x += p.vx;
      p.y += p.vy;
      p.vy += 0.34;
      p.vx *= 0.985;
      p.rot += p.vrot;
      p.alpha -= 0.012;
      if (p.alpha > 0) {
        alive = true;
        ctx.save();
        ctx.globalAlpha = Math.max(0, p.alpha);
        ctx.translate(p.x, p.y);
        ctx.rotate(p.rot);
        ctx.fillStyle = p.color;
        ctx.fillRect(-p.size / 2, -p.size / 2, p.size, p.size * 0.65);
        ctx.restore();
      }
    });
    frame++;
    if (alive && frame < 140) {
      requestAnimationFrame(tick);
    } else {
      canvas.remove();
    }
  };
  requestAnimationFrame(tick);
}

/* ==================== 3. MAGNETIC HOVER BUTTON ==================== */
export function MagneticButton({
  children,
  onClick,
  className = '',
  disabled = false,
  title,
}: {
  children: React.ReactNode;
  onClick?: () => void;
  className?: string;
  disabled?: boolean;
  title?: string;
}) {
  const ref = useRef<HTMLButtonElement>(null);
  const x = useMotionValue(0);
  const y = useMotionValue(0);
  const sx = useSpring(x, { stiffness: 260, damping: 18, mass: 0.2 });
  const sy = useSpring(y, { stiffness: 260, damping: 18, mass: 0.2 });

  return (
    <motion.button
      ref={ref}
      disabled={disabled}
      title={title}
      style={{ x: sx, y: sy }}
      whileTap={{ scale: 0.95 }}
      onMouseMove={(e) => {
        if (!ref.current || disabled) return;
        const r = ref.current.getBoundingClientRect();
        x.set((e.clientX - (r.left + r.width / 2)) * 0.22);
        y.set((e.clientY - (r.top + r.height / 2)) * 0.22);
      }}
      onMouseLeave={() => {
        x.set(0);
        y.set(0);
      }}
      onClick={() => {
        playSpellSound('click');
        onClick?.();
      }}
      className={className}
    >
      {children}
    </motion.button>
  );
}

/* ==================== 4. ANIMATED ROLLING NUMBER ==================== */
export function AnimatedNumber({
  value,
  decimals = 0,
  suffix = '',
}: {
  value: number;
  decimals?: number;
  suffix?: string;
}) {
  const [display, setDisplay] = useState(0);
  useEffect(() => {
    const controls = animate(0, value || 0, {
      duration: 0.9,
      ease: [0.22, 1, 0.36, 1],
      onUpdate: (latest) => setDisplay(latest),
    });
    return () => controls.stop();
  }, [value]);

  const formatted =
    decimals > 0 ? display.toFixed(decimals) : Math.round(display).toLocaleString();
  return (
    <span>
      {formatted}
      {suffix}
    </span>
  );
}

/* ==================== 5. LIVING ATLAS COMPANION ORB ==================== */
export function AtlasCompanionOrb({
  healthScore,
  cUsedPct,
  filesInspected = 0,
  lowRiskRecoverableGb = 0,
  protectedProFiles = 0,
}: {
  healthScore: number;
  cUsedPct: number;
  filesInspected?: number;
  lowRiskRecoverableGb?: number;
  protectedProFiles?: number;
}) {
  const { t } = useI18n();
  const [eye, setEye] = useState({ x: 0, y: 0 });
  const [tipIdx, setTipIdx] = useState<number | null>(null);
  const orbRef = useRef<HTMLButtonElement>(null);

  const companionTips = [
    t('spells.tipCtrlK'),
    filesInspected > 0
      ? t('spells.tipScanned', { count: filesInspected.toLocaleString() })
      : t('spells.tipFirstScan'),
    t('spells.tipGravity'),
    lowRiskRecoverableGb > 0
      ? t('spells.tipRecoverable', { pct: Math.round(cUsedPct), size: fmtGB(lowRiskRecoverableGb) })
      : t('spells.tipPreviewOnly'),
    protectedProFiles > 0
      ? t('spells.tipProtected', { count: protectedProFiles.toLocaleString() })
      : t('spells.tipProtectedDefault'),
    t('spells.tipZeroG'),
  ];

  useEffect(() => {
    const onMove = (e: MouseEvent) => {
      if (!orbRef.current) return;
      const r = orbRef.current.getBoundingClientRect();
      const dx = e.clientX - (r.left + r.width / 2);
      const dy = e.clientY - (r.top + r.height / 2);
      const dist = Math.hypot(dx, dy) || 1;
      const max = 3.2;
      setEye({ x: (dx / dist) * Math.min(max, dist / 45), y: (dy / dist) * Math.min(max, dist / 45) });
    };
    window.addEventListener('mousemove', onMove);
    return () => window.removeEventListener('mousemove', onMove);
  }, []);

  const stressed = cUsedPct >= 90 || (healthScore > 0 && healthScore < 50);
  const grad = stressed
    ? 'from-rose-400 via-amber-400 to-violet-500'
    : 'from-blue-500 via-indigo-500 to-violet-500';

  return (
    <div className="px-3 py-2.5 border-t border-[#F1EFEA] relative">
      <AnimatePresence>
        {tipIdx !== null && (
          <motion.div
            initial={{ opacity: 0, y: 8, scale: 0.92 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: 6, scale: 0.94 }}
            className="mb-2 rounded-xl border border-blue-200/80 bg-blue-50/90 px-3 py-2 text-[11px] font-medium text-blue-900 shadow-sm"
          >
            {companionTips[tipIdx % companionTips.length]}
          </motion.div>
        )}
      </AnimatePresence>

      <div className="flex items-center gap-2.5">
        <motion.button
          type="button"
          ref={orbRef}
          whileHover={{ scale: 1.12, rotate: [0, -6, 6, 0] }}
          whileTap={{ scale: 0.9 }}
          onClick={() => {
            playSpellSound('pop');
            const next = tipIdx === null ? 0 : (tipIdx + 1) % companionTips.length;
            setTipIdx(next);
            if (next === 0) fireConfettiBurst();
          }}
          title={t('spells.orbTooltip')}
          aria-label={t('spells.orbTooltip')}
          className={`relative h-10 w-10 shrink-0 rounded-2xl bg-gradient-to-br ${grad} shadow-md cursor-pointer flex items-center justify-center`}
        >
          <motion.div
            animate={{ scale: [1, 1.18, 1], opacity: [0.35, 0.1, 0.35] }}
            transition={{ repeat: Infinity, duration: 2.8, ease: 'easeInOut' }}
            className={`absolute inset-0 rounded-2xl bg-gradient-to-br ${grad} blur-md -z-10`}
          />
          <svg width="26" height="26" viewBox="0 0 26 26" aria-hidden="true">
            <circle cx={9 + eye.x} cy={12 + eye.y} r="2.2" fill="#FFFFFF" />
            <circle cx={17 + eye.x} cy={12 + eye.y} r="2.2" fill="#FFFFFF" />
            <path
              d={stressed ? 'M 9.5 18 Q 13 16 16.5 18' : 'M 9.5 16.5 Q 13 19.5 16.5 16.5'}
              stroke="#FFFFFF"
              strokeWidth="1.8"
              strokeLinecap="round"
              fill="none"
            />
          </svg>
        </motion.button>

        <div className="min-w-0 flex-1">
          <div className="text-[11px] font-bold text-slate-800 flex items-center gap-1">
            {t('spells.orbName')} <Sparkles className="h-3 w-3 text-violet-500" />
          </div>
          <div className="text-[10px] text-slate-500 truncate">
            {stressed ? t('spells.orbStressed') : t('spells.orbCalm')}
          </div>
        </div>
      </div>
    </div>
  );
}

/* ==================== 6. STORAGE GRAVITY UNIVERSE (2D PHYSICS CANVAS) ==================== */
interface Bubble {
  name: string;
  path: string;
  gb: number;
  r: number;
  x: number;
  y: number;
  vx: number;
  vy: number;
  color: string;
}

const ORB_PALETTE = ['#3B82F6', '#7C3AED', '#F43F5E', '#F59E0B', '#0EA5E9', '#6366F1', '#FB7185', '#8B5CF6'];

export function StorageGravityUniverse({
  folders,
  onInspectPath,
}: {
  folders: { name?: string; path: string; gb: number }[];
  onInspectPath: (p: string) => void;
}) {
  const { t, lang } = useI18n();
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [zeroG, setZeroG] = useState(true);
  const [hovered, setHovered] = useState<Bubble | null>(null);
  const zeroGRef = useRef(zeroG);
  zeroGRef.current = zeroG;
  const emptyTextRef = useRef(t('spells.gravityEmpty'));
  emptyTextRef.current = t('spells.gravityEmpty');

  const bubblesRef = useRef<Bubble[]>([]);
  const dragRef = useRef<{ idx: number; ox: number; oy: number; lastX: number; lastY: number; moved: boolean } | null>(null);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const W = canvas.clientWidth || 720;
    const H = 270;
    canvas.width = W;
    canvas.height = H;

    const top = folders.slice(0, 14);
    const maxGB = Math.max(...top.map((f) => f.gb || 1), 1);
    bubblesRef.current = top.map((f, i) => {
      const r = Math.max(20, Math.min(52, 18 + Math.sqrt((f.gb || 1) / maxGB) * 34));
      const label = f.name || f.path.split('\\').filter(Boolean).pop() || f.path;
      return {
        name: label,
        path: f.path,
        gb: f.gb || 0,
        r,
        x: r + Math.random() * Math.max(40, W - r * 2),
        y: r + Math.random() * Math.max(40, H - r * 2),
        vx: (Math.random() - 0.5) * 1.4,
        vy: (Math.random() - 0.5) * 1.4,
        color: ORB_PALETTE[i % ORB_PALETTE.length],
      };
    });

    let rafId = 0;
    const ctx = canvas.getContext('2d');

    const loop = () => {
      if (!ctx) return;
      ctx.clearRect(0, 0, W, H);
      const bs = bubblesRef.current;

      if (bs.length === 0) {
        ctx.save();
        ctx.fillStyle = '#94A3B8';
        ctx.textAlign = 'center';
        ctx.font = '500 12px Inter, Cairo, sans-serif';
        ctx.fillText(emptyTextRef.current, W / 2, H / 2);
        ctx.restore();
        return;
      }

      for (let i = 0; i < bs.length; i++) {
        const b = bs[i];
        if (!dragRef.current || dragRef.current.idx !== i) {
          if (!zeroGRef.current) {
            b.vy += 0.22; // Gravity mode!
          } else {
            // Gentle orbital drift in Zero-G
            b.vx += (Math.random() - 0.5) * 0.03;
            b.vy += (Math.random() - 0.5) * 0.03;
          }
          b.vx *= 0.992;
          b.vy *= 0.992;
          b.x += b.vx;
          b.y += b.vy;

          if (b.x - b.r < 4) { b.x = b.r + 4; b.vx = Math.abs(b.vx) * 0.8; }
          if (b.x + b.r > W - 4) { b.x = W - b.r - 4; b.vx = -Math.abs(b.vx) * 0.8; }
          if (b.y - b.r < 4) { b.y = b.r + 4; b.vy = Math.abs(b.vy) * 0.8; }
          if (b.y + b.r > H - 4) { b.y = H - b.r - 4; b.vy = -Math.abs(b.vy) * 0.72; }
        }
      }

      // Elastic bubble-to-bubble collisions
      for (let i = 0; i < bs.length; i++) {
        for (let j = i + 1; j < bs.length; j++) {
          const a = bs[i];
          const b = bs[j];
          const dx = b.x - a.x;
          const dy = b.y - a.y;
          const dist = Math.hypot(dx, dy) || 0.01;
          const minDist = a.r + b.r + 3;
          if (dist < minDist) {
            const overlap = (minDist - dist) * 0.5;
            const nx = dx / dist;
            const ny = dy / dist;
            a.x -= nx * overlap;
            a.y -= ny * overlap;
            b.x += nx * overlap;
            b.y += ny * overlap;
            const dvx = b.vx - a.vx;
            const dvy = b.vy - a.vy;
            const imp = (dvx * nx + dvy * ny) * 0.65;
            if (imp < 0) {
              a.vx += imp * nx;
              a.vy += imp * ny;
              b.vx -= imp * nx;
              b.vy -= imp * ny;
            }
          }
        }
      }

      // Render soft glassmorphic orbs
      for (const b of bs) {
        ctx.save();
        ctx.beginPath();
        ctx.arc(b.x, b.y, b.r, 0, Math.PI * 2);
        const grad = ctx.createRadialGradient(b.x - b.r * 0.3, b.y - b.r * 0.3, b.r * 0.1, b.x, b.y, b.r);
        grad.addColorStop(0, `${b.color}CC`);
        grad.addColorStop(1, `${b.color}F2`);
        ctx.fillStyle = grad;
        ctx.shadowColor = `${b.color}38`;
        ctx.shadowBlur = 14;
        ctx.shadowOffsetY = 5;
        ctx.fill();
        ctx.lineWidth = 1.5;
        ctx.strokeStyle = 'rgba(255,255,255,0.7)';
        ctx.stroke();

        ctx.shadowBlur = 0;
        ctx.fillStyle = '#FFFFFF';
        ctx.textAlign = 'center';
        ctx.font = `700 ${b.r > 34 ? 11 : 9}px Inter, sans-serif`;
        const shortName = b.name.length > 12 ? b.name.slice(0, 11) + '…' : b.name;
        ctx.fillText(shortName, b.x, b.y - 1);
        ctx.font = `500 ${b.r > 34 ? 10 : 8.5}px JetBrains Mono, monospace`;
        ctx.fillStyle = 'rgba(255,255,255,0.9)';
        ctx.fillText(`${b.gb.toFixed(0)}G`, b.x, b.y + 12);
        ctx.restore();
      }

      rafId = requestAnimationFrame(loop);
    };

    rafId = requestAnimationFrame(loop);
    return () => cancelAnimationFrame(rafId);
  }, [folders, lang]);

  const hitTest = (e: React.MouseEvent<HTMLCanvasElement>) => {
    const r = e.currentTarget.getBoundingClientRect();
    const mx = e.clientX - r.left;
    const my = e.clientY - r.top;
    const bs = bubblesRef.current;
    for (let i = bs.length - 1; i >= 0; i--) {
      if (Math.hypot(mx - bs[i].x, my - bs[i].y) <= bs[i].r) return { idx: i, mx, my };
    }
    return { idx: -1, mx, my };
  };

  return (
    <div className="space-y-2.5">
      <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
        <span className="text-slate-500">
          {hovered ? (
            <span>
              <strong className="text-slate-900">{hovered.name}</strong> ·{' '}
              <span className="font-mono text-blue-600" dir="ltr">{fmtGB(hovered.gb)}</span> ·{' '}
              <span className="font-mono text-[10px] text-slate-400" dir="ltr">{hovered.path}</span>
            </span>
          ) : (
            t('spells.gravityHint')
          )}
        </span>
        <div className="flex gap-1.5">
          <button
            onClick={() => {
              playSpellSound('whoosh');
              setZeroG(!zeroG);
            }}
            className={`inline-flex items-center gap-1 rounded-xl px-3 py-1 text-[11px] font-semibold cursor-pointer transition ${
              zeroG ? 'bg-violet-50 text-violet-700 border border-violet-200' : 'bg-amber-50 text-amber-800 border border-amber-200'
            }`}
          >
            <Orbit className="h-3.5 w-3.5" /> {zeroG ? t('spells.zeroGFloat') : t('spells.earthGravity')}
          </button>
          <button
            onClick={() => {
              playSpellSound('pop');
              bubblesRef.current.forEach((b) => {
                b.vx = (Math.random() - 0.5) * 14;
                b.vy = -5 - Math.random() * 8;
              });
            }}
            className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-1 text-[11px] font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
          >
            <Zap className="h-3 w-3 text-amber-500" /> {t('spells.shake')}
          </button>
        </div>
      </div>

      <canvas
        ref={canvasRef}
        dir="ltr"
        className="w-full h-[270px] rounded-2xl border border-[#ECEAE4] bg-gradient-to-b from-[#FDFCFA] to-[#F5F3EE] cursor-grab active:cursor-grabbing"
        onMouseDown={(e) => {
          const { idx, mx, my } = hitTest(e);
          if (idx >= 0) {
            const b = bubblesRef.current[idx];
            dragRef.current = { idx, ox: b.x - mx, oy: b.y - my, lastX: mx, lastY: my, moved: false };
          }
        }}
        onMouseMove={(e) => {
          const { idx, mx, my } = hitTest(e);
          setHovered(idx >= 0 ? bubblesRef.current[idx] : null);
          if (dragRef.current) {
            const b = bubblesRef.current[dragRef.current.idx];
            b.vx = (mx - dragRef.current.lastX) * 0.9;
            b.vy = (my - dragRef.current.lastY) * 0.9;
            b.x = mx + dragRef.current.ox;
            b.y = my + dragRef.current.oy;
            if (Math.hypot(mx - dragRef.current.lastX, my - dragRef.current.lastY) > 2) {
              dragRef.current.moved = true;
            }
            dragRef.current.lastX = mx;
            dragRef.current.lastY = my;
          }
        }}
        onMouseUp={() => {
          if (dragRef.current && !dragRef.current.moved) {
            const b = bubblesRef.current[dragRef.current.idx];
            playSpellSound('pop');
            onInspectPath(b.path);
          }
          dragRef.current = null;
        }}
        onMouseLeave={() => {
          dragRef.current = null;
          setHovered(null);
        }}
      />
    </div>
  );
}

/* ==================== 7. LIQUID WAVE 3D TILT DRIVE CARD ==================== */
export function LiquidDriveCard({
  drive,
  onClick,
}: {
  drive: any;
  onClick?: () => void;
}) {
  const { t } = useI18n();
  const pct = drive.used_percent || 0;
  const isCritical = pct >= 90;
  const isWarn = pct >= 75 && pct < 90;
  const waveColor = isCritical ? '#F43F5E' : isWarn ? '#F59E0B' : '#3B82F6';
  const [tilt, setTilt] = useState({ rx: 0, ry: 0 });

  return (
    <motion.div
      onClick={() => {
        playSpellSound('click');
        onClick?.();
      }}
      onMouseMove={(e) => {
        const r = e.currentTarget.getBoundingClientRect();
        const px = (e.clientX - r.left) / r.width - 0.5;
        const py = (e.clientY - r.top) / r.height - 0.5;
        setTilt({ rx: -py * 8, ry: px * 8 });
      }}
      onMouseLeave={() => setTilt({ rx: 0, ry: 0 })}
      animate={{ rotateX: tilt.rx, rotateY: tilt.ry }}
      transition={{ type: 'spring', stiffness: 280, damping: 22 }}
      style={{ transformPerspective: 800 }}
      className="relative overflow-hidden rounded-2xl border border-slate-200/80 bg-white p-3.5 cursor-pointer hover:border-blue-300 shadow-2xs"
    >
      {/* Animated liquid wave fill bar */}
      <div className="flex items-center justify-between text-xs mb-2 relative z-10">
        <span className="font-bold text-slate-900" dir="ltr">{drive.drive} ({drive.fstype})</span>
        <span className="font-mono text-slate-600" dir="ltr">{fmtGB(drive.used_gb)} / {fmtGB(drive.total_gb)} ({pct}%)</span>
      </div>
      <div className="relative h-3 w-full rounded-full bg-slate-100 overflow-hidden z-10">
        <motion.div
          initial={{ width: 0 }}
          animate={{ width: `${Math.min(100, pct)}%` }}
          transition={{ duration: 0.9, ease: [0.22, 1, 0.36, 1] }}
          style={{ backgroundColor: waveColor }}
          className="h-full rounded-full relative overflow-hidden"
        >
          <motion.div
            animate={{ x: ['-100%', '100%'] }}
            transition={{ repeat: Infinity, duration: 2.4, ease: 'linear' }}
            className="absolute inset-0 bg-gradient-to-r from-transparent via-white/35 to-transparent"
          />
        </motion.div>
      </div>
      <div className="mt-1.5 flex justify-between text-[11px] text-slate-500 relative z-10">
        <span>{t('common.free')} <strong className={isCritical ? 'text-rose-600' : 'text-slate-700'} dir="ltr">{fmtGB(drive.free_gb)}</strong></span>
        <span>{t('common.files', { count: (drive.files_count || 0).toLocaleString() })}</span>
      </div>
    </motion.div>
  );
}

/* ==================== 8. RAYCAST-STYLE COMMAND PALETTE (Ctrl+K) ==================== */
export function CommandPalette({
  open,
  onClose,
  lang,
  onNavigate,
  onSetLang,
  onRescan,
  onToggleSound,
  soundOn,
}: {
  open: boolean;
  onClose: () => void;
  lang: Lang;
  onNavigate: (p: PageId) => void;
  onSetLang: (l: Lang) => void;
  onRescan: (cat: string) => void;
  onToggleSound: () => void;
  soundOn: boolean;
}) {
  const { t, dir } = useI18n();
  const [q, setQ] = useState('');

  useEffect(() => {
    if (!open) setQ('');
  }, [open]);

  const pageIds: PageId[] = [
    'command', 'storage', 'files', 'duplicates', 'forgotten', 'projects', 'git',
    'worktrees', 'ai_workspaces', 'applications', 'hardware', 'os_health',
    'performance', 'security', 'cleanup', 'tools', 'history', 'settings',
  ];

  const actions = [
    { id: 'act-confetti', label: t('spells.paletteConfetti'), group: t('spells.paletteGroupMagic'), run: () => fireConfettiBurst() },
    { id: 'act-sound', label: soundOn ? t('app.muteSound') : t('app.enableSound'), group: t('spells.paletteGroupMagic'), run: onToggleSound },
    { id: 'act-rescan', label: t('spells.paletteRescan'), group: t('spells.paletteGroupQuick'), run: () => onRescan('storage') },
    ...SUPPORTED_LANGUAGES.filter((l) => l.code !== lang).map((l) => ({
      id: `lang-${l.code}`,
      label: t('spells.paletteSwitchLang', { native: l.nativeName, english: l.englishName }),
      group: t('spells.paletteGroupLang'),
      run: () => onSetLang(l.code),
    })),
    ...pageIds.map((pid) => {
      const activeLabel = getNavLabel(lang, pid);
      const enLabel = getNavLabel('en', pid);
      return {
        id: `nav-${pid}`,
        label: lang === 'en' ? activeLabel : `${activeLabel} — ${enLabel}`,
        group: getNavGroupLabel(lang, pid),
        run: () => onNavigate(pid),
      };
    }),
  ];

  const filtered = actions.filter((a) => !q.trim() || a.label.toLowerCase().includes(q.toLowerCase()));

  return (
    <AnimatePresence>
      {open && (
        <div className="fixed inset-0 z-50 flex items-start justify-center pt-20 px-4">
          <motion.div
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            onClick={onClose}
            className="fixed inset-0 bg-slate-900/20 backdrop-blur-xs"
          />
          <motion.div
            initial={{ opacity: 0, scale: 0.93, y: -18 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.95, y: -12 }}
            transition={{ type: 'spring', stiffness: 360, damping: 26 }}
            className="relative z-10 w-full max-w-lg rounded-2xl border border-slate-200 bg-white shadow-2xl overflow-hidden"
          >
            <div className="flex items-center gap-2.5 border-b border-slate-100 px-4 py-3">
              <Search className="h-4 w-4 text-blue-500 shrink-0" />
              <input
                autoFocus
                value={q}
                onChange={(e) => setQ(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Escape') onClose();
                  if (e.key === 'Enter' && filtered[0]) {
                    playSpellSound('pop');
                    filtered[0].run();
                    onClose();
                  }
                }}
                placeholder={t('spells.palettePlaceholder')}
                className="flex-1 bg-transparent text-sm text-slate-800 outline-none placeholder:text-slate-400"
              />
              <kbd className="rounded-md bg-slate-100 px-1.5 py-0.5 font-mono text-[10px] text-slate-500">ESC</kbd>
            </div>
            <div className="max-h-80 overflow-y-auto p-2 space-y-0.5">
              {filtered.slice(0, 14).map((item) => (
                <motion.button
                  key={item.id}
                  whileHover={{ x: dir === 'rtl' ? -4 : 4, backgroundColor: '#EFF6FF' }}
                  transition={{ type: 'spring', stiffness: 450, damping: 28 }}
                  onClick={() => {
                    playSpellSound('pop');
                    item.run();
                    onClose();
                  }}
                  className="w-full flex items-center justify-between rounded-xl px-3 py-2 text-start text-xs text-slate-700 cursor-pointer"
                >
                  <span className="font-medium truncate">{item.label}</span>
                  <span className="flex items-center gap-1 text-[10px] text-slate-400 shrink-0">
                    {item.group} <ArrowRight className="h-3 w-3 rtl:rotate-180" />
                  </span>
                </motion.button>
              ))}
            </div>
          </motion.div>
        </div>
      )}
    </AnimatePresence>
  );
}

/* ==================== 9. SUBTLE LIGHT-MODE AMBIENT AURORA ==================== */
export function AmbientAurora() {
  return (
    <div className="pointer-events-none fixed inset-0 overflow-hidden -z-10">
      <motion.div
        animate={{ x: [0, 40, -20, 0], y: [0, -30, 20, 0], scale: [1, 1.08, 0.96, 1] }}
        transition={{ repeat: Infinity, duration: 22, ease: 'easeInOut' }}
        className="absolute -top-24 -left-24 h-[420px] w-[420px] rounded-full bg-blue-300/15 blur-3xl"
      />
      <motion.div
        animate={{ x: [0, -35, 25, 0], y: [0, 35, -20, 0], scale: [1, 0.94, 1.07, 1] }}
        transition={{ repeat: Infinity, duration: 26, ease: 'easeInOut' }}
        className="absolute top-1/3 -right-24 h-[460px] w-[460px] rounded-full bg-violet-300/15 blur-3xl"
      />
      <motion.div
        animate={{ x: [0, 30, -30, 0], y: [0, -25, 15, 0] }}
        transition={{ repeat: Infinity, duration: 30, ease: 'easeInOut' }}
        className="absolute -bottom-28 left-1/3 h-[380px] w-[380px] rounded-full bg-rose-200/15 blur-3xl"
      />
    </div>
  );
}

/* ==================== 10. SPRING TOAST NOTIFICATIONS ==================== */
export function ToastBanner({ message }: { message: string | null }) {
  return (
    <AnimatePresence>
      {message && (
        <motion.div
          initial={{ opacity: 0, y: -18, scale: 0.92 }}
          animate={{ opacity: 1, y: 0, scale: 1 }}
          exit={{ opacity: 0, y: -12, scale: 0.94 }}
          transition={{ type: 'spring', stiffness: 420, damping: 28 }}
          className="fixed top-4 end-5 z-[60] flex items-center gap-2 rounded-2xl border border-blue-200/80 bg-white/95 backdrop-blur px-4 py-2.5 text-xs font-semibold text-slate-800 shadow-lg"
        >
          <CheckCircle2 className="h-4 w-4 text-blue-600 shrink-0" />
          <span>{message}</span>
        </motion.div>
      )}
    </AnimatePresence>
  );
}

/* ==================== 11. MAC-STYLE MAGNIFICATION FLOATING DOCK ==================== */
function DockItem({
  mouseX,
  label,
  active,
  icon: Icon,
  onClick,
}: {
  mouseX: any;
  label: string;
  active: boolean;
  icon: React.ComponentType<any>;
  onClick: () => void;
}) {
  const ref = useRef<HTMLButtonElement>(null);
  const dist = useTransform(mouseX, (val: number) => {
    const bounds = ref.current?.getBoundingClientRect() ?? { x: 0, width: 0 };
    return val - bounds.x - bounds.width / 2;
  });
  const widthSync = useTransform(dist, [-120, 0, 120], [38, 56, 38]);
  const width = useSpring(widthSync, { mass: 0.12, stiffness: 220, damping: 16 });
  const [hovered, setHovered] = useState(false);

  return (
    <div className="relative flex flex-col items-center">
      <AnimatePresence>
        {hovered && (
          <motion.div
            initial={{ opacity: 0, y: 4, scale: 0.9 }}
            animate={{ opacity: 1, y: -6, scale: 1 }}
            exit={{ opacity: 0, y: 4, scale: 0.9 }}
            className="absolute -top-9 whitespace-nowrap rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-[10px] font-semibold text-slate-800 shadow-md pointer-events-none"
          >
            {label}
          </motion.div>
        )}
      </AnimatePresence>
      <motion.button
        ref={ref}
        style={{ width, height: width }}
        whileTap={{ scale: 0.88 }}
        onMouseEnter={() => setHovered(true)}
        onMouseLeave={() => setHovered(false)}
        onClick={() => {
          playSpellSound('click');
          onClick();
        }}
        className={`flex items-center justify-center rounded-2xl border transition-colors cursor-pointer ${
          active
            ? 'bg-gradient-to-br from-blue-600 to-violet-600 text-white border-blue-500 shadow-md'
            : 'bg-white text-slate-600 border-slate-200/80 hover:text-blue-600 hover:border-blue-200 shadow-xs'
        }`}
      >
        <Icon className="h-4 w-4" />
      </motion.button>
      {active && <span className="mt-1 h-1 w-1 rounded-full bg-blue-600" />}
    </div>
  );
}

export function FloatingMagicDock({
  activePage,
  onNavigate,
  onOpenPalette,
}: {
  activePage: PageId;
  onNavigate: (p: PageId) => void;
  onOpenPalette: () => void;
}) {
  const { lang, t } = useI18n();
  const mouseX = useMotionValue(Infinity);
  const items: { id: PageId | 'cmd'; label: string; icon: React.ComponentType<any> }[] = [
    { id: 'command', label: getNavLabel(lang, 'command'), icon: LayoutDashboard },
    { id: 'storage', label: getNavLabel(lang, 'storage'), icon: HardDrive },
    { id: 'duplicates', label: getNavLabel(lang, 'duplicates'), icon: Copy },
    { id: 'worktrees', label: getNavLabel(lang, 'worktrees'), icon: FolderGit2 },
    { id: 'performance', label: t('spells.dockLivePerf'), icon: Gauge },
    { id: 'cleanup', label: getNavLabel(lang, 'cleanup'), icon: Trash2 },
    { id: 'cmd', label: t('app.commandPalette'), icon: Command },
  ];

  return (
    <motion.div
      dir="ltr"
      initial={{ opacity: 0, y: 24 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ delay: 0.25, type: 'spring', stiffness: 260, damping: 24 }}
      onMouseMove={(e) => mouseX.set(e.pageX)}
      onMouseLeave={() => mouseX.set(Infinity)}
      className="fixed bottom-4 left-1/2 -translate-x-1/2 z-40 hidden md:flex items-end gap-2 rounded-3xl border border-[#E5E2DC] bg-white/85 backdrop-blur-md px-3.5 py-2 shadow-[0_12px_36px_-8px_rgba(15,23,42,0.14)]"
    >
      {items.map((it) => (
        <DockItem
          key={it.id}
          mouseX={mouseX}
          label={it.label}
          active={activePage === it.id}
          icon={it.icon}
          onClick={() => (it.id === 'cmd' ? onOpenPalette() : onNavigate(it.id))}
        />
      ))}
    </motion.div>
  );
}

/* ==================== 12. ORBITAL DRIVE SOLAR SYSTEM ==================== */
export function OrbitalDriveSystem({
  drives,
  onSelectDrive,
}: {
  drives: any[];
  onSelectDrive: (drivePath: string) => void;
}) {
  const { t } = useI18n();
  const [hovered, setHovered] = useState<any>(null);

  return (
    <div className="flex flex-col sm:flex-row items-center gap-6">
      <div className="relative h-56 w-56 shrink-0 flex items-center justify-center" dir="ltr">
        {/* Core Sun */}
        <motion.div
          animate={{ scale: [1, 1.07, 1] }}
          transition={{ repeat: Infinity, duration: 3.2, ease: 'easeInOut' }}
          className="h-14 w-14 rounded-full bg-gradient-to-br from-blue-600 via-indigo-600 to-violet-600 flex flex-col items-center justify-center text-white shadow-lg z-10"
        >
          <span className="text-[10px] font-extrabold tracking-wider">ATLAS</span>
          <span className="text-[9px] opacity-80">{t('spells.orbitalDrives', { count: drives.length })}</span>
        </motion.div>

        {/* Orbiting Drive Planets */}
        {drives.slice(0, 4).map((d, idx) => {
          const radius = 48 + idx * 21;
          const pct = d.used_percent || 0;
          const color = pct >= 90 ? '#F43F5E' : pct >= 75 ? '#F59E0B' : idx % 2 === 0 ? '#3B82F6' : '#7C3AED';
          const dur = 12 + idx * 6;
          return (
            <React.Fragment key={d.drive}>
              <div
                className="absolute rounded-full border border-dashed border-slate-200/90 pointer-events-none"
                style={{ width: radius * 2, height: radius * 2 }}
              />
              <motion.div
                animate={{ rotate: 360 }}
                transition={{ repeat: Infinity, duration: dur, ease: 'linear' }}
                className="absolute pointer-events-none"
                style={{ width: radius * 2, height: radius * 2 }}
              >
                <motion.button
                  whileHover={{ scale: 1.35 }}
                  onMouseEnter={() => setHovered(d)}
                  onMouseLeave={() => setHovered(null)}
                  onClick={() => {
                    playSpellSound('pop');
                    onSelectDrive(d.mountpoint || `${d.drive}\\`);
                  }}
                  style={{ backgroundColor: color }}
                  className="pointer-events-auto absolute -top-3 left-1/2 -translate-x-1/2 h-6 w-6 rounded-full text-[10px] font-bold text-white shadow-md flex items-center justify-center cursor-pointer border-2 border-white"
                  title={t('spells.orbitalUsedTitle', { drive: d.drive, pct })}
                >
                  {String(d.drive || '').replace(':', '')}
                </motion.button>
              </motion.div>
            </React.Fragment>
          );
        })}
      </div>

      <div className="flex-1 space-y-2 text-xs w-full">
        <div className="text-xs font-bold text-slate-800">
          {hovered
            ? t('spells.orbitalInspecting', { drive: hovered.drive, pct: hovered.used_percent })
            : t('spells.orbitalHint')}
        </div>
        <div className="grid grid-cols-2 gap-2">
          {drives.map((d) => {
            const pct = d.used_percent || 0;
            const tone = pct >= 90 ? 'border-rose-200 bg-rose-50/50' : pct >= 75 ? 'border-amber-200 bg-amber-50/50' : 'border-blue-100 bg-blue-50/30';
            return (
              <button
                key={d.drive}
                onMouseEnter={() => setHovered(d)}
                onMouseLeave={() => setHovered(null)}
                onClick={() => {
                  playSpellSound('pop');
                  onSelectDrive(d.mountpoint || `${d.drive}\\`);
                }}
                className={`rounded-xl border p-2.5 text-start transition hover:scale-[1.02] cursor-pointer ${tone}`}
              >
                <div className="flex justify-between font-bold text-slate-900">
                  <span dir="ltr">{d.drive}</span>
                  <span className={pct >= 90 ? 'text-rose-600' : 'text-blue-600'}>{pct}%</span>
                </div>
                <div className="text-[10px] text-slate-500 mt-0.5">
                  {t('common.free')} <strong dir="ltr">{fmtGB(d.free_gb)}</strong>
                </div>
              </button>
            );
          })}
        </div>
      </div>
    </div>
  );
}

