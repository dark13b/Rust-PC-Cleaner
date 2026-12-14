"""ATLAS — 1080p Showcase Video Generator with Synthesized Ambient Music & Tactile UI SFX"""
import math
import subprocess
import wave
from pathlib import Path

import arabic_reshaper
import numpy as np
from bidi.algorithm import get_display
from PIL import Image, ImageDraw, ImageFilter, ImageFont

BASE_DIR = Path(__file__).resolve().parent.parent
OUT_DIR = BASE_DIR / "video"
OUT_DIR.mkdir(parents=True, exist_ok=True)

SHOTS_DIR = OUT_DIR / "screenshots"

W, H = 1920, 1080
FPS = 30
DURATION = 36.0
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


FONT_H1 = load_font(True, 66)
FONT_H2 = load_font(True, 44)
FONT_H3 = load_font(True, 30)
FONT_BODY = load_font(False, 26)
FONT_SMALL = load_font(True, 22)
FONT_MONO = load_font(True, 24)


def ease_out_cubic(x: float) -> float:
    x = max(0.0, min(1.0, x))
    return 1.0 - (1.0 - x) ** 3


def ease_out_back(x: float) -> float:
    x = max(0.0, min(1.0, x))
    c1 = 1.70158
    c3 = c1 + 1.0
    return 1.0 + c3 * ((x - 1.0) ** 3) + c1 * ((x - 1.0) ** 2)


# ==================== AUDIO SYNTHESIS (MUSIC + UI SFX) ====================
def synthesize_audio(wav_path: Path):
    print("[*] Synthesizing warm ambient electronic soundtrack + UI SFX...")
    n = int(DURATION * SR)
    t = np.arange(n, dtype=np.float64) / SR
    left = np.zeros(n, dtype=np.float64)
    right = np.zeros(n, dtype=np.float64)

    # 1. Warm Rhodes-style electric piano chord progression (96 BPM -> 2.5s per bar)
    # Cmaj9 -> Am9 -> Fmaj7 -> G6
    chords = [
        [261.63, 329.63, 392.00, 493.88, 587.33],
        [220.00, 261.63, 329.63, 392.00, 493.88],
        [174.61, 220.00, 261.63, 329.63, 392.00],
        [196.00, 246.94, 293.66, 329.63, 440.00],
    ]
    roots = [65.41, 55.00, 43.65, 49.00]
    bar_len = 2.5
    num_bars = int(math.ceil(DURATION / bar_len))

    for b in range(num_bars):
        start_s = b * bar_len
        i0 = int(start_s * SR)
        i1 = min(n, int((start_s + bar_len + 0.35) * SR))
        if i0 >= n:
            break
        seg_t = np.arange(i1 - i0, dtype=np.float64) / SR
        env = np.minimum(1.0, seg_t / 0.08) * np.exp(-seg_t * 0.65)
        chord = chords[b % len(chords)]

        # Warm Rhodes pad + subtle stereo chorus
        pad_l = np.zeros_like(seg_t)
        pad_r = np.zeros_like(seg_t)
        for idx, freq in enumerate(chord):
            # Fundamental + soft 2nd harmonic
            detune = 1.0 + (idx - 2) * 0.0012
            s_l = np.sin(2 * np.pi * freq * detune * seg_t) + 0.18 * np.sin(2 * np.pi * freq * 2.0 * seg_t) * np.exp(-seg_t * 2.5)
            s_r = np.sin(2 * np.pi * freq / detune * seg_t + 0.4) + 0.18 * np.sin(2 * np.pi * freq * 2.0 * seg_t + 0.2) * np.exp(-seg_t * 2.5)
            pad_l += s_l
            pad_r += s_r
        left[i0:i1] += pad_l * env * 0.052
        right[i0:i1] += pad_r * env * 0.052

        # Soft deep sub-bass
        rf = roots[b % len(roots)]
        sub_env = np.minimum(1.0, seg_t / 0.05) * np.exp(-seg_t * 0.55)
        sub = np.sin(2 * np.pi * rf * seg_t) * sub_env * 0.11
        left[i0:i1] += sub
        right[i0:i1] += sub

        # Gentle sparkling arpeggio notes (8th notes inside bar)
        step = bar_len / 8.0
        for s_idx in range(8):
            at = start_s + s_idx * step
            a0 = int(at * SR)
            a1 = min(n, int((at + 0.45) * SR))
            if a0 >= n:
                break
            lt = np.arange(a1 - a0, dtype=np.float64) / SR
            afreq = chord[s_idx % len(chord)] * 2.0
            aenv = np.minimum(1.0, lt / 0.01) * np.exp(-lt * 7.5)
            tone = np.sin(2 * np.pi * afreq * lt) * aenv * 0.028
            pan = 0.5 + 0.35 * math.sin(s_idx * 1.1)
            left[a0:a1] += tone * (1.0 - pan * 0.5)
            right[a0:a1] += tone * (0.5 + pan * 0.5)

    # 2. Soft lo-fi electronic pulse (kick + crisp hat at 96 BPM = 0.625s beat)
    beat_len = 0.625
    rng = np.random.default_rng(42)
    for beat in range(int(DURATION / beat_len)):
        bt = beat * beat_len
        b0 = int(bt * SR)
        if b0 >= n:
            break
        # Soft muted kick on beats 0 and 2
        if beat % 2 == 0:
            k_len = min(n - b0, int(0.18 * SR))
            kt = np.arange(k_len, dtype=np.float64) / SR
            k_freq = 115.0 * np.exp(-kt * 22.0) + 42.0
            k_phase = 2 * np.pi * np.cumsum(k_freq) / SR
            kick = np.sin(k_phase) * np.exp(-kt * 16.0) * 0.16
            left[b0 : b0 + k_len] += kick
            right[b0 : b0 + k_len] += kick
        # Subtle crisp hi-hat on every off-beat
        ht0 = int((bt + beat_len * 0.5) * SR)
        if ht0 < n:
            h_len = min(n - ht0, int(0.055 * SR))
            ht = np.arange(h_len, dtype=np.float64) / SR
            noise = rng.normal(0, 1, h_len)
            # Simple high-pass via first difference
            hp = np.diff(noise, prepend=0)
            hat = hp * np.exp(-ht * 65.0) * 0.018
            left[ht0 : ht0 + h_len] += hat * 0.8
            right[ht0 : ht0 + h_len] += hat * 1.2

    # 3. Tactile UI SFX layered at exact transitions & callouts
    def add_whoosh(time_s: float, dur: float = 0.38):
        i0 = int(time_s * SR)
        i1 = min(n, int((time_s + dur) * SR))
        if i0 >= n or i1 <= i0:
            return
        lt = np.arange(i1 - i0, dtype=np.float64) / SR
        env = np.sin(np.pi * lt / dur) ** 2
        freq = 220.0 + 480.0 * (lt / dur)
        ph = 2 * np.pi * np.cumsum(freq) / SR
        sig = (np.sin(ph) * 0.06 + rng.normal(0, 0.015, len(lt))) * env
        left[i0:i1] += sig * 0.9
        right[i0:i1] += sig * 1.1

    def add_pop(time_s: float, base_f: float = 440.0):
        i0 = int(time_s * SR)
        i1 = min(n, int((time_s + 0.11) * SR))
        if i0 >= n or i1 <= i0:
            return
        lt = np.arange(i1 - i0, dtype=np.float64) / SR
        freq = base_f * (1.0 + 0.9 * (lt / 0.11))
        ph = 2 * np.pi * np.cumsum(freq) / SR
        sig = np.sin(ph) * np.exp(-lt * 32.0) * 0.11
        left[i0:i1] += sig
        right[i0:i1] += sig

    def add_chime(time_s: float):
        for idx, f in enumerate([523.25, 659.25, 783.99, 1046.50]):
            i0 = int((time_s + idx * 0.07) * SR)
            i1 = min(n, int((time_s + idx * 0.07 + 0.65) * SR))
            if i0 >= n or i1 <= i0:
                continue
            lt = np.arange(i1 - i0, dtype=np.float64) / SR
            sig = np.sin(2 * np.pi * f * lt) * np.minimum(1.0, lt / 0.01) * np.exp(-lt * 5.2) * 0.075
            left[i0:i1] += sig
            right[i0:i1] += sig

    # Sync SFX to storyboard!
    add_chime(0.25)
    for ts in [4.5, 10.5, 16.5, 22.5, 28.5, 33.0]:
        add_whoosh(ts - 0.15)
    for ts, f in [(5.4, 420), (6.0, 500), (6.6, 580), (11.5, 480), (12.4, 560), (17.5, 460), (23.5, 520), (29.4, 540)]:
        add_pop(ts, f)
    add_chime(33.2)

    # Smooth fade in/out & soft limiter
    fade_in = np.minimum(1.0, t / 0.6)
    fade_out = np.minimum(1.0, (DURATION - t) / 1.8)
    master = fade_in * fade_out
    left = np.tanh(left * master * 1.15) * 0.88
    right = np.tanh(right * master * 1.15) * 0.88

    stereo = np.stack([left, right], axis=1)
    pcm = (stereo * 32767.0).astype(np.int16)

    with wave.open(str(wav_path), "wb") as wf:
        wf.setnchannels(2)
        wf.setsampwidth(2)
        wf.setframerate(SR)
        wf.writeframes(pcm.tobytes())
    print(f"[OK] Synthesized stereo audio: {wav_path}")


# ==================== VISUAL RENDERING ====================
def make_aurora_bg() -> Image.Image:
    bg = Image.new("RGB", (W, H), (250, 249, 246))
    overlay = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    d = ImageDraw.Draw(overlay)
    d.ellipse([-120, -140, 760, 660], fill=(59, 130, 246, 36))
    d.ellipse([1220, -80, 2100, 780], fill=(124, 58, 237, 34))
    d.ellipse([540, 580, 1480, 1280], fill=(244, 63, 94, 24))
    overlay = overlay.filter(ImageFilter.GaussianBlur(95))
    bg.paste(overlay, (0, 0), overlay)
    return bg


def rounded_screenshot_card(img: Image.Image, target_w: int, target_h: int, zoom: float = 1.0) -> Image.Image:
    iw, ih = img.size
    crop_w = int(iw / zoom)
    crop_h = int(ih / zoom)
    x0 = (iw - crop_w) // 2
    y0 = (ih - crop_h) // 2
    cropped = img.crop((x0, y0, x0 + crop_w, y0 + crop_h)).resize((target_w, target_h), Image.Resampling.LANCZOS)

    mask = Image.new("L", (target_w, target_h), 0)
    md = ImageDraw.Draw(mask)
    md.rounded_rectangle([0, 0, target_w, target_h], radius=28, fill=255)

    card = Image.new("RGBA", (target_w, target_h), (0, 0, 0, 0))
    card.paste(cropped.convert("RGBA"), (0, 0), mask)
    bd = ImageDraw.Draw(card)
    bd.rounded_rectangle([0, 0, target_w - 1, target_h - 1], radius=28, outline=(226, 223, 215, 255), width=3)
    return card


def draw_pill(d: ImageDraw.ImageDraw, x: int, y: int, text: str, bg=(239, 246, 255, 245), fg=(29, 78, 216), border=(191, 219, 254)):
    bbox = d.textbbox((0, 0), text, font=FONT_SMALL)
    tw, th = bbox[2] - bbox[0], bbox[3] - bbox[1]
    pad_x, pad_y = 22, 12
    d.rounded_rectangle([x, y, x + tw + pad_x * 2, y + th + pad_y * 2], radius=24, fill=bg, outline=border, width=2)
    d.text((x + pad_x, y + pad_y - 2), text, font=FONT_SMALL, fill=fg)
    return tw + pad_x * 2


def draw_caption_bar(canvas: Image.Image, ar_text: str, en_sub: str, alpha_t: float):
    a = int(245 * ease_out_cubic(alpha_t))
    if a <= 5:
        return
    bar = Image.new("RGBA", (W, 132), (0, 0, 0, 0))
    bd = ImageDraw.Draw(bar)
    y_off = int((1.0 - ease_out_cubic(alpha_t)) * 30)
    bd.rounded_rectangle([140, 12 + y_off, W - 140, 118 + y_off], radius=26, fill=(255, 255, 255, a), outline=(226, 223, 215, a), width=2)
    ar_shaped = ar(ar_text)
    tb = bd.textbbox((0, 0), ar_shaped, font=FONT_H3)
    tw = tb[2] - tb[0]
    bd.text(((W - tw) // 2, 26 + y_off), ar_shaped, font=FONT_H3, fill=(15, 23, 42, a))
    eb = bd.textbbox((0, 0), en_sub, font=FONT_SMALL)
    ew = eb[2] - eb[0]
    bd.text(((W - ew) // 2, 72 + y_off), en_sub, font=FONT_SMALL, fill=(100, 116, 139, a))
    canvas.paste(bar, (0, H - 142), bar)


def render_video():
    wav_path = OUT_DIR / "atlas_audio.wav"
    mp4_path = OUT_DIR / "ATLAS_Showcase.mp4"
    synthesize_audio(wav_path)

    # Load real ATLAS screenshots
    def load_shot(name: str) -> Image.Image:
        p = SHOTS_DIR / name
        if p.exists():
            return Image.open(p).convert("RGB")
        return Image.new("RGB", (1024, 640), (255, 255, 255))

    shot_cmd = load_shot("final_step_70.png")
    shot_dock = load_shot("final_step_82.png")
    shot_perf = load_shot("final_step_52.png")
    shot_clean = load_shot("final_step_22.png")

    base_bg = make_aurora_bg()

    print(f"[*] Rendering {TOTAL_FRAMES} frames (1920x1080 @ {FPS}fps) directly into ffmpeg...")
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
        "-crf", "18",
        "-pix_fmt", "yuv420p",
        "-c:a", "aac",
        "-b:a", "192k",
        "-shortest",
        str(mp4_path),
    ]
    proc = subprocess.Popen(ffmpeg_cmd, stdin=subprocess.PIPE)

    for f in range(TOTAL_FRAMES):
        t = f / FPS
        frame = base_bg.copy().convert("RGBA")
        d = ImageDraw.Draw(frame)

        # Subtle floating progress bar at top
        prog_w = int((t / DURATION) * W)
        d.rectangle([0, 0, prog_w, 5], fill=(59, 130, 246, 220))

        # === SCENE 1 (0 - 4.5s): INTRO ===
        if t < 4.5:
            p = ease_out_back(min(1.0, t / 0.85))
            # Orbiting rings behind logo
            cx, cy = W // 2, 400
            for rad, col in [(155, (59, 130, 246, 70)), (215, (124, 58, 237, 55))]:
                d.ellipse([cx - rad, cy - rad, cx + rad, cy + rad], outline=col, width=3)
                ang = t * 1.4 + rad
                px = int(cx + math.cos(ang) * rad)
                py = int(cy + math.sin(ang) * rad)
                d.ellipse([px - 10, py - 10, px + 10, py + 10], fill=(col[0], col[1], col[2], 220))

            r_logo = int(78 * p)
            d.rounded_rectangle([cx - r_logo, cy - r_logo, cx + r_logo, cy + r_logo], radius=38, fill=(37, 99, 235, 255))
            d.ellipse([cx - 32, cy - 32, cx + 32, cy + 32], outline=(255, 255, 255, 255), width=6)
            d.polygon([(cx, cy - 22), (cx + 12, cy), (cx, cy + 22), (cx - 12, cy)], fill=(255, 255, 255, 245))

            title = "ATLAS"
            tb = d.textbbox((0, 0), title, font=FONT_H1)
            d.text(((W - (tb[2] - tb[0])) // 2, 510), title, font=FONT_H1, fill=(15, 23, 42))

            sub_ar = ar("مركز ذكاء الحاسوب الشخصي")
            sb = d.textbbox((0, 0), sub_ar, font=FONT_H2)
            d.text(((W - (sb[2] - sb[0])) // 2, 595), sub_ar, font=FONT_H2, fill=(59, 130, 246))

            en_s = "Personal Computer Intelligence Center  ·  Rust 32-Thread Engine  ·  18 Interactive Views"
            eb = d.textbbox((0, 0), en_s, font=FONT_BODY)
            d.text(((W - (eb[2] - eb[0])) // 2, 668), en_s, font=FONT_BODY, fill=(100, 116, 139))

        # === SCENE 2 (4.5 - 10.5s): COMMAND CENTER ===
        elif t < 10.5:
            lt = t - 4.5
            zoom = 1.0 + 0.06 * ease_out_cubic(lt / 6.0)
            card = rounded_screenshot_card(shot_cmd, 1280, 740, zoom=zoom)
            slide = int((1.0 - ease_out_cubic(lt / 0.7)) * 50)
            frame.paste(card, (90, 95 + slide), card)

            # Right side animated KPI cards
            kpis = [
                ("59 / 100", ar("مؤشر صحة الجهاز"), (37, 99, 235), 0.5),
                ("8,311,048", ar("ملف تم فحصه بدقة"), (124, 58, 237), 1.1),
                ("147.53 GB", ar("مساحة قابلة للاسترداد"), (244, 63, 94), 1.7),
            ]
            for idx, (val, lbl, col, delay) in enumerate(kpis):
                kp = ease_out_back((lt - delay) / 0.55)
                if kp <= 0.02:
                    continue
                kx = 1415 + int((1.0 - kp) * 120)
                ky = 135 + idx * 215
                d.rounded_rectangle([kx, ky, kx + 425, ky + 175], radius=26, fill=(255, 255, 255, 248), outline=(226, 223, 215), width=2)
                d.rounded_rectangle([kx, ky, kx + 12, ky + 175], radius=6, fill=col)
                d.text((kx + 36, ky + 32), val, font=FONT_H2, fill=col)
                d.text((kx + 36, ky + 102), lbl, font=FONT_H3, fill=(51, 65, 85))

            draw_caption_bar(frame, "لوحة قيادة ذكية تعرض صحة جهازك بالكامل في 6 محاور حقيقية", "Command Center · Live Health Scores, Storage Saturation & Priority Alerts", lt / 0.6)

        # === SCENE 3 (10.5 - 16.5s): RUST 32-THREAD ENGINE ===
        elif t < 16.5:
            lt = t - 10.5
            h_ar = ar("محرك فحص عميق بلغة Rust — 32 مسار متوازي")
            hb = d.textbbox((0, 0), h_ar, font=FONT_H2)
            d.text(((W - (hb[2] - hb[0])) // 2, 85), h_ar, font=FONT_H2, fill=(15, 23, 42))

            # Two Bento comparison cards
            d.rounded_rectangle([150, 190, 920, 560], radius=28, fill=(255, 255, 255, 248), outline=(226, 223, 215), width=2)
            d.text((195, 225), "Speed Comparison (8.3M Files)", font=FONT_H3, fill=(15, 23, 42))

            p_bar = ease_out_cubic(lt / 1.4)
            # Python bar
            d.text((195, 300), "Python Scanner — 21.7 min", font=FONT_BODY, fill=(100, 116, 139))
            d.rounded_rectangle([195, 342, 195 + int(660 * p_bar), 382], radius=14, fill=(203, 213, 225))
            # Rust bar
            d.text((195, 420), "Rust (32-Thread + BLAKE3) — 4.4 min  (5x Faster!)", font=FONT_BODY, fill=(37, 99, 235))
            d.rounded_rectangle([195, 462, 195 + int(180 * p_bar), 502], radius=14, fill=(59, 130, 246))

            # Right card: Accuracy & Duplicates
            d.rounded_rectangle([980, 190, 1770, 560], radius=28, fill=(255, 255, 255, 248), outline=(226, 223, 215), width=2)
            d.text((1025, 225), "Deep Accuracy & Zero Deleted Files", font=FONT_H3, fill=(15, 23, 42))
            dups_num = int(13487 * ease_out_cubic(lt / 1.5))
            d.text((1025, 295), f"{dups_num:,}", font=FONT_H1, fill=(124, 58, 237))
            d.text((1025, 375), "Verified BLAKE3 Redundant Files (91.03 GB)", font=FONT_BODY, fill=(71, 85, 105))
            draw_pill(d, 1025, 445, "GetCompressedFileSizeW Allocated Bytes", bg=(239, 246, 255, 255), fg=(29, 78, 216))
            draw_pill(d, 1025, 500, "Recycle Bin Excluded + Live Exists Check", bg=(245, 243, 255, 255), fg=(109, 40, 217), border=(221, 214, 254))

            # Bottom 3 tech pills
            px = 260
            for txt in ["rayon 32-Thread Parallel Walk", "BLAKE3 Cryptographic Hashing", "SQLite Local History (atlas.db)"]:
                w_p = draw_pill(d, px, 635, txt, bg=(255, 255, 255, 250), fg=(30, 41, 59), border=(203, 213, 225))
                px += w_p + 34

            draw_caption_bar(frame, "فحص عميق وسريع جداً بلغة Rust مع تحقق مباشر من وجود الملفات على القرص", "Rust Parallel Engine · Real Allocated Disk Size · Zero Ghost or Deleted Files", lt / 0.6)

        # === SCENE 4 (16.5 - 22.5s): GRAVITY UNIVERSE & ORBITAL SOLAR SYSTEM ===
        elif t < 22.5:
            lt = t - 16.5
            zoom = 1.0 + 0.07 * ease_out_cubic(lt / 6.0)
            card = rounded_screenshot_card(shot_dock, 1380, 760, zoom=zoom)
            frame.paste(card, (270, 90), card)

            # Floating playful feature pills
            p1 = ease_out_back((lt - 0.5) / 0.5)
            if p1 > 0.05:
                draw_pill(d, 60, 160 + int((1 - p1) * 30), "Physics Gravity Universe", bg=(245, 243, 255, 250), fg=(109, 40, 217), border=(196, 181, 253))
            p2 = ease_out_back((lt - 1.0) / 0.5)
            if p2 > 0.05:
                draw_pill(d, 1510, 220 + int((1 - p2) * 30), "Orbital Drive Solar System", bg=(239, 246, 255, 250), fg=(29, 78, 216), border=(147, 197, 253))
            p3 = ease_out_back((lt - 1.5) / 0.5)
            if p3 > 0.05:
                draw_pill(d, 1510, 680 + int((1 - p3) * 30), "macOS Magnification Dock", bg=(255, 241, 242, 250), fg=(190, 18, 60), border=(253, 164, 175))

            draw_caption_bar(frame, "تفاعل حي مع مجلداتك عبر فيزياء الجاذبية والنظام الشمسي وشريط Dock العائم", "Interactive Gravity Canvas · Click-to-Drilldown Treemap · Living ATLAS Companion Orb", lt / 0.6)

        # === SCENE 5 (22.5 - 28.5s): LIVE TELEMETRY & PROTECTION ===
        elif t < 28.5:
            lt = t - 22.5
            zoom = 1.0 + 0.05 * ease_out_cubic(lt / 6.0)
            card = rounded_screenshot_card(shot_perf, 1260, 720, zoom=zoom)
            frame.paste(card, (90, 105), card)

            # Right feature stack
            feats = [
                ("Live Monitor (2s)", ar("مراقبة CPU / RAM / GPU لحظياً"), (37, 99, 235)),
                ("Safe Recycle Bin", ar("حذف آمن مع تأكيد صريح"), (244, 63, 94)),
                ("10,126 Protected", ar("حماية مشاريع CAD / BIM / 3D"), (124, 58, 237)),
            ]
            for idx, (en_t, ar_t, col) in enumerate(feats):
                kp = ease_out_back((lt - 0.4 - idx * 0.45) / 0.5)
                if kp <= 0.02:
                    continue
                kx = 1395 + int((1 - kp) * 100)
                ky = 150 + idx * 205
                d.rounded_rectangle([kx, ky, kx + 445, ky + 165], radius=24, fill=(255, 255, 255, 248), outline=(226, 223, 215), width=2)
                d.ellipse([kx + 28, ky + 34, kx + 50, ky + 56], fill=col)
                d.text((kx + 66, ky + 28), en_t, font=FONT_H3, fill=col)
                d.text((kx + 32, ky + 92), ar_t, font=FONT_BODY, fill=(51, 65, 85))

            draw_caption_bar(frame, "مراقبة أداء لحظية كل ثانيتين، فاحص ملفات مباشر، وحماية كاملة لمشاريعك الهندسية", "Real-Time Telemetry · Live Disk Inspector Drawer · Zero Automatic Deletions", lt / 0.6)

        # === SCENE 6 (28.5 - 33.0s): 18 PAGES, CTRL+K & BILINGUAL ===
        elif t < 33.0:
            lt = t - 28.5
            zoom = 1.0 + 0.05 * ease_out_cubic(lt / 4.5)
            card = rounded_screenshot_card(shot_clean, 1340, 740, zoom=zoom)
            frame.paste(card, (290, 95), card)
            draw_pill(d, 70, 180, "Ctrl+K Command Palette", bg=(239, 246, 255, 250), fg=(29, 78, 216))
            draw_pill(d, 1560, 180, "AR / EN RTL Support", bg=(245, 243, 255, 250), fg=(109, 40, 217), border=(221, 214, 254))
            draw_pill(d, 70, 680, "157 Git Repos · 105 Worktrees", bg=(255, 251, 235, 250), fg=(180, 83, 9), border=(253, 230, 138))

            draw_caption_bar(frame, "18 صفحة متكاملة، تدقيق Git وWorktrees، وبحث فوري Ctrl+K باللغتين", "18 Full Views · Interactive Cleanup Simulator · Export JSON & CSV", lt / 0.6)

        # === SCENE 7 (33.0 - 36.0s): OUTRO ===
        else:
            lt = t - 33.0
            p = ease_out_back(min(1.0, lt / 0.7))
            cx, cy = W // 2, 430
            r_l = int(68 * p)
            d.rounded_rectangle([cx - r_l, cy - r_l, cx + r_l, cy + r_l], radius=32, fill=(37, 99, 235, 255))
            d.ellipse([cx - 28, cy - 28, cx + 28, cy + 28], outline=(255, 255, 255, 255), width=5)

            t1 = "ATLAS"
            b1 = d.textbbox((0, 0), t1, font=FONT_H1)
            d.text(((W - (b1[2] - b1[0])) // 2, 520), t1, font=FONT_H1, fill=(15, 23, 42))

            t2 = ar("خصوصية تامة 100% على جهازك — بدون رفع أي بيانات")
            b2 = d.textbbox((0, 0), t2, font=FONT_H3)
            d.text(((W - (b2[2] - b2[0])) // 2, 608), t2, font=FONT_H3, fill=(71, 85, 105))

            url_pill = "http://127.0.0.1:8742"
            ub = d.textbbox((0, 0), url_pill, font=FONT_MONO)
            uw = ub[2] - ub[0]
            draw_pill(d, (W - uw - 44) // 2, 675, url_pill, bg=(239, 246, 255, 255), fg=(29, 78, 216))

        proc.stdin.write(frame.convert("RGB").tobytes())

    proc.stdin.close()
    rc = proc.wait()
    if rc == 0 and mp4_path.exists():
        mb = mp4_path.stat().st_size / (1024 * 1024)
        print(f"[OK] Rendered ATLAS Showcase Video: {mp4_path} ({mb:.2f} MB)")
    else:
        raise RuntimeError(f"ffmpeg failed with exit code {rc}")


if __name__ == "__main__":
    render_video()
