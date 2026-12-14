"""ATLAS — Hollywood-Grade 1080p 60fps Interactive Product Film with Cinematic Transitions & Sound Design"""
import math
import subprocess
import wave
from pathlib import Path

import arabic_reshaper
import numpy as np
from bidi.algorithm import get_display
from PIL import Image, ImageChops, ImageDraw, ImageFilter, ImageFont

BASE_DIR = Path(__file__).resolve().parent.parent
OUT_DIR = BASE_DIR / "video"
OUT_DIR.mkdir(parents=True, exist_ok=True)

SHOTS_DIR = OUT_DIR / "screenshots"

W, H = 1920, 1080
FPS = 60
DURATION = 34.0
TOTAL_FRAMES = int(DURATION * FPS)
SR = 44100


def ar(text: str) -> str:
    return get_display(arabic_reshaper.reshape(text))


def load_font(bold: bool, size: int) -> ImageFont.FreeTypeFont:
    candidates = (
        [r"C:\Windows\Fonts\segoeuib.ttf", r"C:\Windows\Fonts\arialbd.ttf"]
        if bold
        else [r"C:\Windows\Fonts\segoeui.ttf", r"C:\Windows\Fonts\arial.ttf"]
    )
    for c in candidates:
        if Path(c).exists():
            return ImageFont.truetype(c, size)
    return ImageFont.load_default()


FONT_HERO = load_font(True, 92)
FONT_H1 = load_font(True, 64)
FONT_H2 = load_font(True, 42)
FONT_H3 = load_font(True, 30)
FONT_BODY = load_font(False, 25)
FONT_SMALL = load_font(True, 21)
FONT_TINY = load_font(True, 17)


def clamp01(x: float) -> float:
    return max(0.0, min(1.0, x))


def ease_out_expo(x: float) -> float:
    x = clamp01(x)
    return 1.0 if x == 1.0 else 1.0 - (2.0 ** (-10.0 * x))


def ease_in_out_cubic(x: float) -> float:
    x = clamp01(x)
    return 4 * x * x * x if x < 0.5 else 1 - ((-2 * x + 2) ** 3) / 2


def ease_out_back(x: float) -> float:
    x = clamp01(x)
    c1 = 1.70158
    c3 = c1 + 1.0
    return 1.0 + c3 * ((x - 1.0) ** 3) + c1 * ((x - 1.0) ** 2)


# ==================== CINEMATIC HOLLYWOOD AUDIO ENGINE ====================
def synthesize_cinematic_audio(wav_path: Path):
    print("[*] Synthesizing Hollywood trailer soundtrack, risers, sub-drops & interactive SFX...")
    n = int(DURATION * SR)
    t = np.arange(n, dtype=np.float64) / SR
    left = np.zeros(n, dtype=np.float64)
    right = np.zeros(n, dtype=np.float64)
    rng = np.random.default_rng(777)

    # 1. Lush Cinematic Electronic Progression (108 BPM -> 2.222s per bar)
    # Dmaj9 -> Bm9 -> Gmaj7 -> A6sus4 (uplifting, Apple-event feel!)
    chords = [
        [293.66, 369.99, 440.00, 554.37, 659.25],
        [246.94, 293.66, 369.99, 440.00, 554.37],
        [196.00, 246.94, 293.66, 369.99, 440.00],
        [220.00, 277.18, 329.63, 392.00, 493.88],
    ]
    roots = [73.42, 61.74, 49.00, 55.00]
    bar_len = 2.2222
    num_bars = int(math.ceil(DURATION / bar_len))

    for b in range(num_bars):
        s0 = b * bar_len
        i0 = int(s0 * SR)
        i1 = min(n, int((s0 + bar_len + 0.5) * SR))
        if i0 >= n:
            break
        lt = np.arange(i1 - i0, dtype=np.float64) / SR
        env = np.minimum(1.0, lt / 0.12) * np.exp(-lt * 0.55)
        chord = chords[b % len(chords)]

        pad_l = np.zeros_like(lt)
        pad_r = np.zeros_like(lt)
        for idx, f in enumerate(chord):
            det = 1.0 + (idx - 2) * 0.0018
            # Rich warm saw-sine hybrid pad
            w_l = np.sin(2 * np.pi * f * det * lt) + 0.25 * np.sin(2 * np.pi * f * 2 * det * lt) * np.exp(-lt * 1.8)
            w_r = np.sin(2 * np.pi * f / det * lt + 0.5) + 0.25 * np.sin(2 * np.pi * f * 2 / det * lt + 0.3) * np.exp(-lt * 1.8)
            pad_l += w_l
            pad_r += w_r
        left[i0:i1] += pad_l * env * 0.055
        right[i0:i1] += pad_r * env * 0.055

        # Deep warm bass pulse
        rf = roots[b % len(roots)]
        sub_env = np.minimum(1.0, lt / 0.04) * np.exp(-lt * 0.5)
        sub = (np.sin(2 * np.pi * rf * lt) + 0.22 * np.sin(2 * np.pi * rf * 2 * lt)) * sub_env * 0.12
        left[i0:i1] += sub
        right[i0:i1] += sub

        # Driving 16th-note modern tech pluck arpeggio (builds energy after intro!)
        if s0 >= 3.5 and s0 < 31.0:
            step = bar_len / 8.0
            for k in range(8):
                at = s0 + k * step
                a0 = int(at * SR)
                a1 = min(n, int((at + 0.32) * SR))
                if a0 >= n:
                    break
                at_arr = np.arange(a1 - a0, dtype=np.float64) / SR
                af = chord[(k * 2) % len(chord)] * (2.0 if k % 2 == 0 else 1.0)
                aenv = np.minimum(1.0, at_arr / 0.008) * np.exp(-at_arr * 9.5)
                plk = (np.sin(2 * np.pi * af * at_arr) + 0.3 * np.sin(2 * np.pi * af * 3 * at_arr) * np.exp(-at_arr * 22)) * aenv * 0.036
                pan = 0.5 + 0.42 * math.sin((b * 8 + k) * 0.9)
                left[a0:a1] += plk * (1.1 - pan * 0.6)
                right[a0:a1] += plk * (0.5 + pan * 0.6)

    # 2. Modern Punchy Electronic Groove (108 BPM = 0.555s beat)
    beat_len = bar_len / 4.0
    for beat in range(int(DURATION / beat_len)):
        bt = beat * beat_len
        if bt < 3.8 or bt > 31.2:
            continue
        b0 = int(bt * SR)
        if b0 >= n:
            break
        if beat % 2 == 0:
            kl = min(n - b0, int(0.20 * SR))
            kt = np.arange(kl, dtype=np.float64) / SR
            kf = 135.0 * np.exp(-kt * 25.0) + 44.0
            kick = np.sin(2 * np.pi * np.cumsum(kf) / SR) * np.exp(-kt * 14.0) * 0.21
            left[b0 : b0 + kl] += kick
            right[b0 : b0 + kl] += kick
        # Crisp off-beat shaker/hat
        h0 = int((bt + beat_len * 0.5) * SR)
        if h0 < n:
            hl = min(n - h0, int(0.05 * SR))
            ht = np.arange(hl, dtype=np.float64) / SR
            hp = np.diff(rng.normal(0, 1, hl), prepend=0)
            hat = hp * np.exp(-ht * 70.0) * 0.022
            left[h0 : h0 + hl] += hat * 0.75
            right[h0 : h0 + hl] += hat * 1.25

    # 3. Hollywood Cinematic SFX: Sub-Booms, Risers, Stereo Whip-Whooshes, Cursor Clicks & Chimes
    def add_sub_boom(time_s: float, strength: float = 0.34):
        i0 = int(time_s * SR)
        i1 = min(n, int((time_s + 1.1) * SR))
        if i0 >= n or i1 <= i0:
            return
        lt = np.arange(i1 - i0, dtype=np.float64) / SR
        freq = 95.0 * np.exp(-lt * 4.2) + 34.0
        sig = np.sin(2 * np.pi * np.cumsum(freq) / SR) * np.minimum(1.0, lt / 0.01) * np.exp(-lt * 3.1) * strength
        left[i0:i1] += sig
        right[i0:i1] += sig

    def add_riser_whoosh(end_s: float, dur: float = 0.65, pan_dir: float = 1.0):
        start_s = max(0.0, end_s - dur)
        i0 = int(start_s * SR)
        i1 = min(n, int((end_s + 0.15) * SR))
        if i0 >= n or i1 <= i0:
            return
        lt = np.arange(i1 - i0, dtype=np.float64) / SR
        total_d = (i1 - i0) / SR
        u = lt / total_d
        env = (np.sin(np.pi * u) ** 1.6) * (0.3 + 0.7 * u)
        freq = 160.0 + 950.0 * (u ** 2)
        ph = 2 * np.pi * np.cumsum(freq) / SR
        noise = rng.normal(0, 0.032, len(lt))
        sig = (np.sin(ph) * 0.08 + noise) * env
        pan = 0.5 + 0.45 * pan_dir * (2 * u - 1)
        left[i0:i1] += sig * (1.0 - pan * 0.5)
        right[i0:i1] += sig * (0.5 + pan * 0.5)

    def add_cursor_click(time_s: float, pitch: float = 620.0):
        i0 = int(time_s * SR)
        i1 = min(n, int((time_s + 0.09) * SR))
        if i0 >= n or i1 <= i0:
            return
        lt = np.arange(i1 - i0, dtype=np.float64) / SR
        freq = pitch * (1.0 + 0.85 * (lt / 0.09))
        sig = np.sin(2 * np.pi * np.cumsum(freq) / SR) * np.exp(-lt * 36.0) * 0.13
        left[i0:i1] += sig
        right[i0:i1] += sig

    def add_sparkle_chime(time_s: float):
        for idx, f in enumerate([587.33, 739.99, 880.00, 1174.66, 1318.51]):
            i0 = int((time_s + idx * 0.055) * SR)
            i1 = min(n, int((time_s + idx * 0.055 + 0.85) * SR))
            if i0 >= n or i1 <= i0:
                continue
            lt = np.arange(i1 - i0, dtype=np.float64) / SR
            sig = np.sin(2 * np.pi * f * lt) * np.minimum(1.0, lt / 0.008) * np.exp(-lt * 4.5) * 0.072
            left[i0:i1] += sig * (1.0 if idx % 2 == 0 else 0.7)
            right[i0:i1] += sig * (0.7 if idx % 2 == 0 else 1.0)

    # Exact Hollywood Transition Sync Points!
    # Transitions at: 4.0s, 10.0s, 16.0s, 22.0s, 27.5s, 31.2s
    add_sub_boom(0.15, 0.30)
    add_sparkle_chime(0.35)
    transitions = [4.0, 10.0, 16.0, 22.0, 27.5, 31.2]
    for idx, ts in enumerate(transitions):
        add_riser_whoosh(ts, dur=0.58, pan_dir=1.0 if idx % 2 == 0 else -1.0)
        add_sub_boom(ts, 0.28)

    # Interactive cursor clicks & celebration pops
    for ts, p in [
        (5.3, 560), (6.5, 680), (7.7, 780),
        (11.4, 620), (12.6, 740),
        (17.8, 520), (19.6, 660),
        (23.5, 600), (25.2, 720),
        (28.6, 640), (29.8, 820),
    ]:
        add_cursor_click(ts, p)
    add_sparkle_chime(29.85)  # Confetti burst!
    add_sparkle_chime(31.4)   # Grand Finale!

    fade_in = np.minimum(1.0, t / 0.35)
    fade_out = np.minimum(1.0, (DURATION - t) / 1.6)
    master = fade_in * fade_out
    left = np.tanh(left * master * 1.18) * 0.90
    right = np.tanh(right * master * 1.18) * 0.90

    stereo = np.stack([left, right], axis=1)
    pcm = (stereo * 32767.0).astype(np.int16)
    with wave.open(str(wav_path), "wb") as wf:
        wf.setnchannels(2)
        wf.setsampwidth(2)
        wf.setframerate(SR)
        wf.writeframes(pcm.tobytes())
    print(f"[OK] Synthesized cinematic stereo audio: {wav_path}")


# ==================== VISUAL UTILITIES & HOLLYWOOD FX ====================
def make_bg_frame(t: float) -> Image.Image:
    # Subtle animated warm off-white canvas with drifting pastel bokeh orbs
    bg = Image.new("RGBA", (W, H), (250, 249, 246, 255))
    d = ImageDraw.Draw(bg)
    b1x = int(280 + math.sin(t * 0.45) * 180)
    b1y = int(180 + math.cos(t * 0.35) * 110)
    b2x = int(1620 + math.cos(t * 0.4) * 170)
    b2y = int(340 + math.sin(t * 0.5) * 130)
    b3x = int(960 + math.sin(t * 0.3 + 2.0) * 240)
    b3y = int(880 + math.cos(t * 0.4) * 90)
    # Soft translucent pastel circles (fast without per-frame GaussianBlur!)
    for (cx, cy, r, col) in [
        (b1x, b1y, 440, (59, 130, 246, 18)),
        (b1x, b1y, 260, (59, 130, 246, 14)),
        (b2x, b2y, 460, (124, 58, 237, 17)),
        (b2x, b2y, 270, (124, 58, 237, 13)),
        (b3x, b3y, 420, (244, 63, 94, 13)),
    ]:
        d.ellipse([cx - r, cy - r, cx + r, cy + r], fill=col)

    # Subtle floating micro bokeh particles (parallax)
    for i in range(18):
        px = int(((i * 197 + t * (28 + (i % 4) * 12)) % (W + 80)) - 40)
        py = int((i * 113 + math.sin(t * 0.9 + i) * 35) % H)
        pr = 4 + (i % 4) * 2
        col = [(59, 130, 246, 45), (124, 58, 237, 40), (244, 63, 94, 35), (245, 158, 11, 35)][i % 4]
        d.ellipse([px - pr, py - pr, px + pr, py + pr], fill=col)
    return bg


def make_glass_window(shot: Image.Image, tw: int, th: int, zoom: float = 1.0, pan_x: float = 0.0, pan_y: float = 0.0) -> Image.Image:
    iw, ih = shot.size
    cw = max(100, int(iw / zoom))
    ch = max(100, int(ih / zoom))
    x0 = max(0, min(iw - cw, int((iw - cw) / 2 + pan_x)))
    y0 = max(0, min(ih - ch, int((ih - ch) / 2 + pan_y)))
    cropped = shot.crop((x0, y0, x0 + cw, y0 + ch)).resize((tw, th), Image.Resampling.BILINEAR)

    # Add macOS-style subtle white top bar + crisp border
    frame = Image.new("RGBA", (tw + 24, th + 24), (0, 0, 0, 0))
    fd = ImageDraw.Draw(frame)
    # Soft drop shadow
    fd.rounded_rectangle([14, 18, tw + 20, th + 22], radius=28, fill=(15, 23, 42, 26))
    fd.rounded_rectangle([8, 10, tw + 16, th + 16], radius=26, fill=(15, 23, 42, 18))

    mask = Image.new("L", (tw, th), 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, tw, th], radius=24, fill=255)
    frame.paste(cropped.convert("RGBA"), (10, 6), mask)
    fd.rounded_rectangle([10, 6, tw + 9, th + 5], radius=24, outline=(220, 217, 210, 255), width=3)
    return frame


def draw_cursor(d: ImageDraw.ImageDraw, x: int, y: int, click_t: float = -1.0):
    # Expanding shockwave click ripple!
    if 0.0 <= click_t <= 0.55:
        u = click_t / 0.55
        r1 = int(12 + u * 62)
        a1 = int(210 * (1.0 - u))
        d.ellipse([x - r1, y - r1, x + r1, y + r1], outline=(59, 130, 246, a1), width=4)
        r2 = int(6 + u * 36)
        d.ellipse([x - r2, y - r2, x + r2, y + r2], fill=(124, 58, 237, int(90 * (1.0 - u))))

    # Sleek glowing vector cursor pointer
    pts = [(x, y), (x, y + 32), (x + 9, y + 24), (x + 17, y + 36), (x + 22, y + 33), (x + 14, y + 21), (x + 25, y + 21)]
    shadow = [(px + 2, py + 3) for px, py in pts]
    d.polygon(shadow, fill=(15, 23, 42, 70))
    d.polygon(pts, fill=(15, 23, 42, 255), outline=(255, 255, 255, 255))


def draw_pill(d: ImageDraw.ImageDraw, x: int, y: int, text: str, bg=(239, 246, 255, 250), fg=(29, 78, 216), border=(147, 197, 253)):
    bb = d.textbbox((0, 0), text, font=FONT_SMALL)
    tw, th = bb[2] - bb[0], bb[3] - bb[1]
    px, py = 22, 11
    d.rounded_rectangle([x, y, x + tw + px * 2, y + th + py * 2], radius=24, fill=bg, outline=border, width=2)
    d.text((x + px, y + py - 2), text, font=FONT_SMALL, fill=fg)
    return tw + px * 2


def draw_cinematic_caption(frame: Image.Image, ar_txt: str, en_txt: str, p: float):
    u = ease_out_expo(p)
    if u <= 0.02:
        return
    d = ImageDraw.Draw(frame)
    y_off = int((1.0 - u) * 38)
    a = int(246 * u)
    bx0, by0, bx1, by1 = 180, H - 128 + y_off, W - 180, H - 22 + y_off
    d.rounded_rectangle([bx0, by0, bx1, by1], radius=26, fill=(255, 255, 255, a), outline=(226, 223, 215, a), width=2)
    sh = ar(ar_txt)
    b1 = d.textbbox((0, 0), sh, font=FONT_H3)
    d.text(((W - (b1[2] - b1[0])) // 2, by0 + 14), sh, font=FONT_H3, fill=(15, 23, 42, a))
    b2 = d.textbbox((0, 0), en_txt, font=FONT_SMALL)
    d.text(((W - (b2[2] - b2[0])) // 2, by0 + 60), en_txt, font=FONT_SMALL, fill=(100, 116, 139, a))


# ==================== INDIVIDUAL SCENE RENDERERS ====================
def render_scene_1(t: float) -> Image.Image:
    # 0.0 - 4.0s: Grand Orbital Intro + Kinetic Typography
    fr = make_bg_frame(t)
    d = ImageDraw.Draw(fr)
    cx, cy = W // 2, 410
    p = ease_out_back(t / 0.85)

    # Expanding cinematic shockwave ring at launch
    if t < 1.2:
        su = t / 1.2
        sr = int(60 + su * 520)
        d.ellipse([cx - sr, cy - sr, cx + sr, cy + sr], outline=(59, 130, 246, int(140 * (1 - su))), width=5)

    # 3 Concentric glowing orbits
    for idx, (rad, spd, col) in enumerate([(140, 1.8, (59, 130, 246)), (205, -1.25, (124, 58, 237)), (275, 0.9, (244, 63, 94))]):
        rr = int(rad * ease_out_expo(t / 0.9))
        d.ellipse([cx - rr, cy - rr, cx + rr, cy + rr], outline=(col[0], col[1], col[2], 70), width=3)
        ang = t * spd + idx * 2.1
        px, py = int(cx + math.cos(ang) * rr), int(cy + math.sin(ang) * rr)
        d.ellipse([px - 11, py - 11, px + 11, py + 11], fill=(col[0], col[1], col[2], 235), outline=(255, 255, 255, 255), width=2)

    # Central Compass Crest
    r_box = int(84 * p)
    d.rounded_rectangle([cx - r_box, cy - r_box, cx + r_box, cy + r_box], radius=40, fill=(37, 99, 235, 255), outline=(255, 255, 255, 255), width=4)
    d.ellipse([cx - 36, cy - 36, cx + 36, cy + 36], outline=(255, 255, 255, 245), width=6)
    ang_n = math.sin(t * 2.4) * 0.25
    pts = [
        (cx + int(math.sin(ang_n) * 28), cy - int(math.cos(ang_n) * 28)),
        (cx + 12, cy),
        (cx - int(math.sin(ang_n) * 28), cy + int(math.cos(ang_n) * 28)),
        (cx - 12, cy),
    ]
    d.polygon(pts, fill=(255, 255, 255, 255))

    # Staggered Hero Title
    if t > 0.35:
        tp = ease_out_expo((t - 0.35) / 0.65)
        y_s = int((1 - tp) * 40)
        b1 = d.textbbox((0, 0), "ATLAS", font=FONT_HERO)
        d.text(((W - (b1[2] - b1[0])) // 2, 520 + y_s), "ATLAS", font=FONT_HERO, fill=(15, 23, 42, int(255 * tp)))
    if t > 0.65:
        tp2 = ease_out_expo((t - 0.65) / 0.65)
        sh = ar("مركز ذكاء الحاسوب الشخصي — الجيل الجديد")
        b2 = d.textbbox((0, 0), sh, font=FONT_H2)
        d.text(((W - (b2[2] - b2[0])) // 2, 635 + int((1 - tp2) * 30)), sh, font=FONT_H2, fill=(37, 99, 235, int(255 * tp2)))
    if t > 1.0:
        tp3 = ease_out_expo((t - 1.0) / 0.6)
        sub = "32-Thread Rust Engine  ·  Physics Universe  ·  Live Telemetry  ·  18 Interactive Views"
        b3 = d.textbbox((0, 0), sub, font=FONT_BODY)
        d.text(((W - (b3[2] - b3[0])) // 2, 710), sub, font=FONT_BODY, fill=(100, 116, 139, int(255 * tp3)))
    return fr


def render_scene_2(lt: float, shot_cmd: Image.Image) -> Image.Image:
    # 4.0 - 10.0s: Interactive Command Center with Animated Cursor + Live Health Gauge + Pop-in KPIs
    fr = make_bg_frame(lt + 4.0)
    d = ImageDraw.Draw(fr)
    zoom = 1.02 + 0.08 * ease_in_out_cubic(lt / 6.0)
    win = make_glass_window(shot_cmd, 1270, 740, zoom=zoom, pan_x=lt * 6, pan_y=lt * 2)
    slide = int((1.0 - ease_out_expo(lt / 0.7)) * 80)
    fr.paste(win, (70, 82 + slide), win)

    # Right Side Live Animated Health Ring + 2 KPI Cards
    rx, ry = 1385, 88
    d.rounded_rectangle([rx, ry, rx + 465, ry + 265], radius=28, fill=(255, 255, 255, 250), outline=(226, 223, 215), width=2)
    # Animated Arc Gauge
    score_val = int(59 * ease_out_expo(lt / 1.4))
    gx, gy, gr = rx + 110, ry + 135, 76
    d.arc([gx - gr, gy - gr, gx + gr, gy + gr], 0, 360, fill=(241, 239, 234), width=14)
    d.arc([gx - gr, gy - gr, gx + gr, gy + gr], -90, -90 + int(360 * score_val / 100), fill=(59, 130, 246), width=14)
    d.text((gx - 28, gy - 26), str(score_val), font=FONT_H2, fill=(15, 23, 42))
    d.text((gx - 20, gy + 24), "/100", font=FONT_TINY, fill=(148, 163, 184))
    d.text((rx + 215, ry + 78), ar("صحة الجهاز"), font=FONT_H3, fill=(15, 23, 42))
    d.text((rx + 215, ry + 126), "ATLAS Index", font=FONT_SMALL, fill=(59, 130, 246))
    d.text((rx + 215, ry + 162), "6 Verified Domains", font=FONT_TINY, fill=(100, 116, 139))

    # Pop-in KPI Cards synced with audio pops (lt=1.3s, 2.5s)
    for idx, (val, lbl, col, delay) in enumerate([
        ("8,311,048", ar("ملف تم فحصه بدقة"), (124, 58, 237), 1.0),
        ("147.53 GB", ar("مساحة قابلة للاسترداد"), (244, 63, 94), 2.1),
    ]):
        kp = ease_out_back((lt - delay) / 0.5)
        if kp > 0.02:
            kx = rx + int((1 - kp) * 140)
            ky = ry + 295 + idx * 215
            d.rounded_rectangle([kx, ky, kx + 465, ky + 185], radius=26, fill=(255, 255, 255, 250), outline=(226, 223, 215), width=2)
            d.rounded_rectangle([kx, ky, kx + 14, ky + 185], radius=7, fill=col)
            d.text((kx + 38, ky + 34), val, font=FONT_H2, fill=col)
            d.text((kx + 38, ky + 106), lbl, font=FONT_H3, fill=(51, 65, 85))

    # Animated Interactive Cursor clicking KPIs & C: drive!
    if lt < 2.2:
        u = ease_in_out_cubic(lt / 2.2)
        cx, cy = int(420 + u * 210), int(260 + math.sin(u * math.pi) * -60 + u * 180)
        draw_cursor(d, cx, cy, click_t=lt - 1.3)
    elif lt < 4.5:
        u = ease_in_out_cubic((lt - 2.2) / 2.3)
        cx, cy = int(630 + u * 380), int(440 - u * 160)
        draw_cursor(d, cx, cy, click_t=lt - 2.5)
    else:
        u = ease_in_out_cubic((lt - 4.5) / 1.5)
        cx, cy = int(1010 + u * 450), int(280 + u * 240)
        draw_cursor(d, cx, cy, click_t=lt - 3.7)

    draw_cinematic_caption(fr, "لوحة قيادة تفاعلية ذكية تعرض صحة جهازك بالكامل في 6 محاور حقيقية", "Command Center · Animated Gauges · 3D Tilt Drives · Real-Time Risk Insights", lt / 0.55)
    return fr


def render_scene_3(lt: float) -> Image.Image:
    # 10.0 - 16.0s: Live 32-Thread Rust Parallel Engine Visualizer!
    fr = make_bg_frame(lt + 10.0)
    d = ImageDraw.Draw(fr)

    h_ar = ar("محرك فحص عميق بلغة Rust — 32 مسار يعمل بالتوازي")
    hb = d.textbbox((0, 0), h_ar, font=FONT_H2)
    d.text(((W - (hb[2] - hb[0])) // 2, 58), h_ar, font=FONT_H2, fill=(15, 23, 42))

    # Left Card: Live 32-Thread Racing Laser Bars!
    d.rounded_rectangle([100, 150, 960, 820], radius=30, fill=(255, 255, 255, 250), outline=(226, 223, 215), width=2)
    d.text((140, 182), "32-Thread Parallel NVMe Scanner (rayon)", font=FONT_H3, fill=(15, 23, 42))
    d.text((140, 224), "Live multi-core work-stealing pipeline across C:, D:, E:, F:", font=FONT_TINY, fill=(100, 116, 139))

    for i in range(16):
        y = 268 + i * 31
        # Left 16 threads + Right 16 threads
        for col_i in range(2):
            tid = i + col_i * 16
            x0 = 140 + col_i * 400
            phase = (lt * (1.8 + (tid % 5) * 0.35) + tid * 0.27) % 1.0
            bw = int(45 + ease_out_expo(min(1.0, lt / 1.5)) * (250 + math.sin(lt * 5 + tid) * 55))
            bw = max(40, min(335, bw))
            d.rounded_rectangle([x0, y, x0 + 340, y + 18], radius=9, fill=(241, 245, 249))
            bar_col = (59, 130, 246) if tid % 3 == 0 else ((124, 58, 237) if tid % 3 == 1 else (14, 165, 233))
            d.rounded_rectangle([x0, y, x0 + bw, y + 18], radius=9, fill=bar_col)
            # Glowing pulse head
            hx = x0 + int(phase * bw)
            d.ellipse([hx - 5, y + 4, hx + 5, y + 14], fill=(255, 255, 255, 230))

    # Right Top Card: 5x Speed Race
    d.rounded_rectangle([1000, 150, 1820, 465], radius=30, fill=(255, 255, 255, 250), outline=(226, 223, 215), width=2)
    d.text((1045, 185), "Speed Benchmark (8,311,048 Files)", font=FONT_H3, fill=(15, 23, 42))
    p_b = ease_out_expo(lt / 1.3)
    d.text((1045, 252), "Python Single-Thread — 21.7 min", font=FONT_BODY, fill=(100, 116, 139))
    d.rounded_rectangle([1045, 290, 1045 + int(710 * p_b), 328], radius=14, fill=(203, 213, 225))
    d.text((1045, 355), "Rust 32-Thread + BLAKE3 — 4.4 min (5x Faster!)", font=FONT_BODY, fill=(37, 99, 235))
    d.rounded_rectangle([1045, 393, 1045 + int(175 * p_b), 431], radius=14, fill=(59, 130, 246))

    # Right Bottom Card: BLAKE3 Verified Duplicates & Zero Deleted Files
    d.rounded_rectangle([1000, 495, 1820, 820], radius=30, fill=(255, 255, 255, 250), outline=(226, 223, 215), width=2)
    dup_c = int(13487 * ease_out_expo(lt / 1.6))
    d.text((1045, 525), f"{dup_c:,}", font=FONT_HERO, fill=(124, 58, 237))
    d.text((1045, 632), "Verified BLAKE3 Redundant Files (91.03 GB Recoverable)", font=FONT_BODY, fill=(51, 65, 85))
    draw_pill(d, 1045, 686, "Real Allocated Bytes (GetCompressedFileSizeW)", bg=(239, 246, 255, 255), fg=(29, 78, 216))
    draw_pill(d, 1045, 748, "Zero Deleted Files (Recycle Bin Excluded + Live Verify)", bg=(245, 243, 255, 255), fg=(109, 40, 217), border=(196, 181, 253))

    draw_cinematic_caption(fr, "سرعة خارقة ودقة عالية بفضل Rust + BLAKE3 — مع استبعاد كامل للملفات المحذوفة", "Rust Parallel Scanner · 5x Faster · Zero Ghost Files · Real Windows Disk Allocation", lt / 0.5)
    return fr


def render_scene_4(lt: float, shot_dock: Image.Image) -> Image.Image:
    # 16.0 - 22.0s: Live Animated Physics Gravity Universe + Real UI + Orbiting Planets!
    fr = make_bg_frame(lt + 16.0)
    d = ImageDraw.Draw(fr)

    # Background real screenshot tilted/framed on left
    win = make_glass_window(shot_dock, 1140, 720, zoom=1.04 + 0.05 * (lt / 6.0))
    fr.paste(win, (75, 92), win)

    # Right Panel: Live Animated Physics Orbs Simulation (actual colliding orbs!)
    px0, py0, px1, py1 = 1255, 92, 1845, 455
    d.rounded_rectangle([px0, py0, px1, py1], radius=28, fill=(255, 255, 255, 250), outline=(226, 223, 215), width=2)
    d.text((px0 + 28, py0 + 22), "Live Gravity Universe", font=FONT_H3, fill=(15, 23, 42))
    d.text((px0 + 28, py0 + 58), "Drag, toss & bounce your largest folders", font=FONT_TINY, fill=(100, 116, 139))

    orbs = [
        ("Users", "423G", 52, (59, 130, 246), 140, 195, 1.3, 0.9),
        ("AppData", "264G", 44, (124, 58, 237), 310, 220, -1.1, 1.4),
        ("Program", "175G", 38, (244, 63, 94), 455, 185, 1.5, -1.0),
        ("Projects", "126G", 34, (245, 158, 11), 220, 300, -1.4, -1.2),
        ("Games", "98G", 30, (14, 165, 233), 405, 295, 1.2, 1.1),
    ]
    for idx, (nm, sz, r, col, bx, by, vx, vy) in enumerate(orbs):
        ox = px0 + int(bx + math.sin(lt * vx + idx) * 42)
        oy = py0 + int(by + math.cos(lt * vy + idx * 1.5) * 32)
        d.ellipse([ox - r, oy - r, ox + r, oy + r], fill=(col[0], col[1], col[2], 235), outline=(255, 255, 255, 245), width=3)
        nb = d.textbbox((0, 0), nm, font=FONT_TINY)
        d.text((ox - (nb[2] - nb[0]) // 2, oy - 16), nm, font=FONT_TINY, fill=(255, 255, 255))
        sb = d.textbbox((0, 0), sz, font=FONT_TINY)
        d.text((ox - (sb[2] - sb[0]) // 2, oy + 2), sz, font=FONT_TINY, fill=(255, 255, 255, 220))

    # Bottom-Right Panel: Live Orbiting Solar System!
    sx0, sy0, sx1, sy1 = 1255, 480, 1845, 818
    d.rounded_rectangle([sx0, sy0, sx1, sy1], radius=28, fill=(255, 255, 255, 250), outline=(226, 223, 215), width=2)
    scx, scy = sx0 + 185, sy0 + 172
    d.ellipse([scx - 36, scy - 36, scx + 36, scy + 36], fill=(37, 99, 235, 255))
    d.text((scx - 24, scy - 10), "ATLAS", font=FONT_TINY, fill=(255, 255, 255))
    for i, (rad, lbl, col, spd) in enumerate([(68, "C", (244, 63, 94), 2.2), (102, "E", (245, 158, 11), -1.5), (134, "D", (59, 130, 246), 1.1)]):
        d.ellipse([scx - rad, scy - rad, scx + rad, scy + rad], outline=(226, 232, 240), width=2)
        a = lt * spd + i * 2.0
        px, py = int(scx + math.cos(a) * rad), int(scy + math.sin(a) * rad)
        d.ellipse([px - 15, py - 15, px + 15, py + 15], fill=col, outline=(255, 255, 255), width=3)
        d.text((px - 5, py - 10), lbl, font=FONT_TINY, fill=(255, 255, 255))
    d.text((sx0 + 360, sy0 + 85), ar("النظام الشمسي"), font=FONT_H3, fill=(15, 23, 42))
    d.text((sx0 + 360, sy0 + 132), "Orbital Drives", font=FONT_SMALL, fill=(59, 130, 246))
    d.text((sx0 + 360, sy0 + 172), "C: 95.5%  ·  E: 76.4%", font=FONT_TINY, fill=(100, 116, 139))
    d.text((sx0 + 360, sy0 + 206), "macOS Magic Dock", font=FONT_TINY, fill=(124, 58, 237))

    # Animated Cursor dragging an orb & clicking dock!
    cur_x = int(1420 + math.sin(lt * 1.4) * 140)
    cur_y = int(280 + math.cos(lt * 1.6) * 55)
    draw_cursor(d, cur_x, cur_y, click_t=lt - 1.8 if lt < 3.2 else lt - 3.6)

    draw_cinematic_caption(fr, "تجربة بصرية حيّة: فيزياء الجاذبية للمجلدات، النظام الشمسي للأقراص، وDock عائم", "Interactive Physics Canvas · Orbiting Drive Planets · macOS Magnification Dock", lt / 0.5)
    return fr


def render_scene_5(lt: float, shot_perf: Image.Image) -> Image.Image:
    # 22.0 - 27.5s: Live Telemetry Monitor (2s) with Live Streaming Waveform + Safety Shield
    fr = make_bg_frame(lt + 22.0)
    d = ImageDraw.Draw(fr)
    win = make_glass_window(shot_perf, 1190, 720, zoom=1.03 + 0.06 * (lt / 5.5))
    fr.paste(win, (75, 92), win)

    # Right Top: Live Streaming Telemetry Graph (drawn dynamically!)
    rx, ry = 1305, 92
    d.rounded_rectangle([rx, ry, rx + 540, ry + 355], radius=28, fill=(255, 255, 255, 250), outline=(226, 223, 215), width=2)
    pulse = int(120 + 135 * abs(math.sin(lt * 4.0)))
    d.ellipse([rx + 28, ry + 28, rx + 44, ry + 44], fill=(59, 130, 246, pulse))
    d.text((rx + 56, ry + 20), "LIVE TELEMETRY (2s Poll)", font=FONT_SMALL, fill=(37, 99, 235))

    # Draw live animated RAM & CPU waveforms
    pts_ram = []
    pts_cpu = []
    for s in range(42):
        gx = rx + 35 + s * 11
        val_r = 81 + math.sin(lt * 3.0 + s * 0.28) * 5.5 + math.cos(s * 0.5) * 2.5
        val_c = 28 + math.sin(lt * 4.5 + s * 0.42) * 14.0 + math.cos(lt * 2 + s * 0.2) * 6.0
        pts_ram.append((gx, ry + 315 - int(val_r * 2.2)))
        pts_cpu.append((gx, ry + 315 - int(val_c * 2.2)))
    d.line(pts_ram, fill=(244, 63, 94, 245), width=5)
    d.line(pts_cpu, fill=(59, 130, 246, 245), width=5)
    d.text((rx + 35, ry + 68), "RAM 80.7%", font=FONT_TINY, fill=(244, 63, 94))
    d.text((rx + 150, ry + 68), "CPU 14.2%", font=FONT_TINY, fill=(59, 130, 246))
    d.text((rx + 265, ry + 68), "RTX 4070 · 54°C", font=FONT_TINY, fill=(124, 58, 237))

    # Right Bottom: Safety & Protected Assets Card
    d.rounded_rectangle([rx, ry + 380, rx + 540, ry + 725], radius=28, fill=(255, 255, 255, 250), outline=(226, 223, 215), width=2)
    d.text((rx + 32, ry + 410), ar("حماية كاملة لأصولك الهندسية"), font=FONT_H3, fill=(15, 23, 42))
    d.text((rx + 32, ry + 460), "10,126 Protected Source Files", font=FONT_H3, fill=(124, 58, 237))
    draw_pill(d, rx + 32, ry + 518, "AutoCAD · Revit · ETABS · Blender · Unreal", bg=(245, 243, 255, 255), fg=(109, 40, 217), border=(221, 214, 254))
    draw_pill(d, rx + 32, ry + 580, "Safe Recycle Bin Only (Explicit Confirm)", bg=(255, 241, 242, 255), fg=(190, 18, 60), border=(253, 164, 175))
    draw_pill(d, rx + 32, ry + 642, "Live Disk Inspector Drawer", bg=(239, 246, 255, 255), fg=(29, 78, 216))

    draw_cinematic_caption(fr, "مراقبة حية للأداء كل ثانيتين، فاحص ملفات مباشر، وحماية كاملة لملفاتك الهندسية", "Live CPU/RAM/GPU Telemetry · Safe Recycle Bin Confirmation · Protected Engineering Assets", lt / 0.5)
    return fr


def render_scene_6(lt: float, shot_clean: Image.Image) -> Image.Image:
    # 27.5 - 31.2s: Cleanup Celebration + Confetti Explosion + Ctrl+K Palette!
    fr = make_bg_frame(lt + 27.5)
    d = ImageDraw.Draw(fr)
    win = make_glass_window(shot_clean, 1320, 730, zoom=1.03 + 0.05 * (lt / 3.7))
    fr.paste(win, (295, 88), win)

    # Floating Ctrl+K Command Palette Card popping in!
    kp = ease_out_back((lt - 0.5) / 0.45)
    if kp > 0.05:
        cx, cy = 960, 420
        pw, ph = int(680 * kp), int(250 * kp)
        d.rounded_rectangle([cx - pw // 2, cy - ph // 2, cx + pw // 2, cy + ph // 2], radius=28, fill=(255, 255, 255, 252), outline=(59, 130, 246, 220), width=3)
        if kp > 0.7:
            d.text((cx - 290, cy - 88), "Ctrl+K  ·  ATLAS Command Palette", font=FONT_H3, fill=(37, 99, 235))
            d.text((cx - 290, cy - 30), ">  Reclaim 147.53 GB  ·  Run Rust Fast Scan", font=FONT_BODY, fill=(15, 23, 42))
            d.text((cx - 290, cy + 20), ">  Switch AR / EN RTL  ·  157 Git Repos · 105 Worktrees", font=FONT_BODY, fill=(100, 116, 139))

    # Celebratory Confetti Explosion at lt >= 2.2s!
    if lt >= 2.1:
        ct = lt - 2.1
        colors = [(59, 130, 246), (124, 58, 237), (244, 63, 94), (245, 158, 11), (14, 165, 233)]
        for i in range(55):
            ang = -math.pi / 2 + ((i % 19) - 9) * 0.16
            spd = 320 + (i % 7) * 95
            px = int(W // 2 + math.cos(ang) * spd * ct)
            py = int(H * 0.55 + math.sin(ang) * spd * ct + 260 * ct * ct)
            c = colors[i % len(colors)]
            d.rectangle([px - 7, py - 5, px + 7, py + 5], fill=(c[0], c[1], c[2], max(0, int(255 * (1 - ct / 1.6)))))

    draw_cinematic_caption(fr, "مخطط تنظيف تفاعلي، لوحة أوامر Ctrl+K، و18 صفحة متكاملة بالعربية والإنجليزية", "Interactive Recovery Calculator · Raycast-Style Ctrl+K · Full AR/EN RTL Support", lt / 0.45)
    return fr


def render_scene_7(lt: float) -> Image.Image:
    # 31.2 - 34.0s: Grand Finale Outro
    fr = make_bg_frame(lt + 31.2)
    d = ImageDraw.Draw(fr)
    cx, cy = W // 2, 410
    p = ease_out_back(lt / 0.65)
    r_b = int(78 * p)
    d.rounded_rectangle([cx - r_b, cy - r_b, cx + r_b, cy + r_b], radius=36, fill=(37, 99, 235, 255), outline=(255, 255, 255, 255), width=4)
    d.ellipse([cx - 32, cy - 32, cx + 32, cy + 32], outline=(255, 255, 255, 255), width=6)

    b1 = d.textbbox((0, 0), "ATLAS", font=FONT_HERO)
    d.text(((W - (b1[2] - b1[0])) // 2, 515), "ATLAS", font=FONT_HERO, fill=(15, 23, 42))
    sh = ar("خصوصية تامة 100% محلياً على جهازك — سريع، آمن، وتفاعلي")
    b2 = d.textbbox((0, 0), sh, font=FONT_H3)
    d.text(((W - (b2[2] - b2[0])) // 2, 635), sh, font=FONT_H3, fill=(71, 85, 105))
    url = "http://127.0.0.1:8742"
    ub = d.textbbox((0, 0), url, font=FONT_H3)
    draw_pill(d, (W - (ub[2] - ub[0]) - 44) // 2, 705, url, bg=(239, 246, 255, 255), fg=(29, 78, 216))
    return fr


# ==================== HOLLYWOOD TRANSITION COMPOSITOR ====================
def apply_hollywood_transition(img_a: Image.Image, img_b: Image.Image, u: float, kind: str) -> Image.Image:
    """Blends scene A into scene B using Hollywood-grade motion transitions."""
    u = ease_in_out_cubic(u)
    if kind == "whip_zoom":
        # Dive-zoom through A into B with subtle radial light flash
        s_a = 1.0 + u * 0.45
        aw, ah = int(W / s_a), int(H / s_a)
        a_crop = img_a.crop(((W - aw) // 2, (H - ah) // 2, (W + aw) // 2, (H + ah) // 2)).resize((W, H), Image.Resampling.BILINEAR)
        out = Image.blend(a_crop, img_b, u)
        flash = int(math.sin(u * math.pi) * 95)
        if flash > 4:
            ov = Image.new("RGBA", (W, H), (255, 255, 255, flash))
            out = Image.alpha_composite(out, ov)
        return out

    if kind == "diagonal_prism":
        # Sweeping diagonal light-blade wipe + RGB chromatic edge!
        mask = Image.new("L", (W, H), 0)
        md = ImageDraw.Draw(mask)
        sweep = int(-420 + u * (W + 840))
        md.polygon([(0, 0), (sweep, 0), (sweep - 380, H), (0, H)], fill=255)
        out = Image.composite(img_b, img_a, mask)
        d = ImageDraw.Draw(out)
        # Glowing violet-blue laser blade along wipe edge
        d.line([(sweep, 0), (sweep - 380, H)], fill=(124, 58, 237, 220), width=18)
        d.line([(sweep + 10, 0), (sweep - 370, H)], fill=(59, 130, 246, 240), width=8)
        d.line([(sweep + 4, 0), (sweep - 376, H)], fill=(255, 255, 255, 255), width=4)
        return out

    if kind == "iris_portal":
        # Expanding circular glowing portal from center!
        mask = Image.new("L", (W, H), 0)
        md = ImageDraw.Draw(mask)
        rad = max(10, int(u * 1250))
        md.ellipse([W // 2 - rad, H // 2 - rad, W // 2 + rad, H // 2 + rad], fill=255)
        out = Image.composite(img_b, img_a, mask)
        d = ImageDraw.Draw(out)
        d.ellipse([W // 2 - rad, H // 2 - rad, W // 2 + rad, H // 2 + rad], outline=(59, 130, 246, 220), width=14)
        d.ellipse([W // 2 - rad + 4, H // 2 - rad + 4, W // 2 + rad - 4, H // 2 + rad - 4], outline=(255, 255, 255, 255), width=5)
        return out

    if kind == "split_curtain":
        # Cinematic horizontal split reveal from center!
        mask = Image.new("L", (W, H), 0)
        md = ImageDraw.Draw(mask)
        hh = int(u * (H // 2 + 20))
        md.rectangle([0, H // 2 - hh, W, H // 2 + hh], fill=255)
        out = Image.composite(img_b, img_a, mask)
        d = ImageDraw.Draw(out)
        d.line([(0, H // 2 - hh), (W, H // 2 - hh)], fill=(124, 58, 237, 220), width=6)
        d.line([(0, H // 2 + hh), (W, H // 2 + hh)], fill=(59, 130, 246, 220), width=6)
        return out

    # Whip-pan horizontal glide
    shift = int(u * W)
    out = Image.new("RGBA", (W, H), (250, 249, 246, 255))
    out.paste(img_a, (-shift, 0))
    out.paste(img_b, (W - shift, 0))
    return out


def render_hollywood_video():
    wav_path = OUT_DIR / "atlas_hollywood_audio.wav"
    mp4_path = OUT_DIR / "ATLAS_Showcase_Hollywood.mp4"
    if not wav_path.exists():
        synthesize_cinematic_audio(wav_path)

    def load_shot(name: str) -> Image.Image:
        p = SHOTS_DIR / name
        return Image.open(p).convert("RGB") if p.exists() else Image.new("RGB", (1024, 640), (255, 255, 255))

    shot_cmd = load_shot("final_step_70.png")
    shot_dock = load_shot("final_step_82.png")
    shot_perf = load_shot("final_step_52.png")
    shot_clean = load_shot("final_step_22.png")

    def scene_by_idx(idx: int, lt: float) -> Image.Image:
        if idx == 0:
            return render_scene_1(lt)
        if idx == 1:
            return render_scene_2(lt, shot_cmd)
        if idx == 2:
            return render_scene_3(lt)
        if idx == 3:
            return render_scene_4(lt, shot_dock)
        if idx == 4:
            return render_scene_5(lt, shot_perf)
        if idx == 5:
            return render_scene_6(lt, shot_clean)
        return render_scene_7(lt)

    # Scene start times & Hollywood transition styles (0.55s overlap!)
    starts = [0.0, 4.0, 10.0, 16.0, 22.0, 27.5, 31.2, 34.0]
    trans_kinds = ["whip_zoom", "diagonal_prism", "iris_portal", "split_curtain", "whip_pan", "whip_zoom"]
    tr_dur = 0.52

    print(f"[*] Rendering {TOTAL_FRAMES} silky 60fps frames (1920x1080) with Hollywood transitions...")
    ffmpeg_cmd = [
        "ffmpeg", "-y",
        "-f", "rawvideo",
        "-vcodec", "rawvideo",
        "-s", f"{W}x{H}",
        "-pix_fmt", "rgb24",
        "-r", str(FPS),
        "-i", "-",
        "-i", str(wav_path),
        "-c:v", "libx264",
        "-preset", "medium",
        "-crf", "17",
        "-pix_fmt", "yuv420p",
        "-c:a", "aac",
        "-b:a", "256k",
        "-shortest",
        str(mp4_path),
    ]
    proc = subprocess.Popen(ffmpeg_cmd, stdin=subprocess.PIPE)

    for f in range(TOTAL_FRAMES):
        t = f / FPS
        # Find active scene
        s_idx = 0
        for i in range(len(starts) - 1):
            if starts[i] <= t < starts[i + 1]:
                s_idx = i
                break

        # Check if inside Hollywood transition window to next scene
        next_start = starts[s_idx + 1]
        if s_idx < len(trans_kinds) and (next_start - tr_dur) <= t < next_start:
            u = (t - (next_start - tr_dur)) / tr_dur
            img_a = scene_by_idx(s_idx, t - starts[s_idx])
            img_b = scene_by_idx(s_idx + 1, max(0.0, t - (next_start - tr_dur)))
            frame = apply_hollywood_transition(img_a, img_b, u, trans_kinds[s_idx])
        else:
            frame = scene_by_idx(s_idx, t - starts[s_idx])

        # Crisp top cinematic progress hairline
        d = ImageDraw.Draw(frame)
        d.rectangle([0, 0, int((t / DURATION) * W), 5], fill=(59, 130, 246, 235))
        proc.stdin.write(frame.convert("RGB").tobytes())

    proc.stdin.close()
    rc = proc.wait()
    if rc == 0 and mp4_path.exists():
        mb = mp4_path.stat().st_size / (1024 * 1024)
        print(f"[OK] Rendered Hollywood 60fps Showcase: {mp4_path} ({mb:.2f} MB)")
    else:
        raise RuntimeError(f"ffmpeg failed with exit code {rc}")


if __name__ == "__main__":
    render_hollywood_video()
