#!/usr/bin/env python3
"""Generate ncvi icons (macOS .icns, transparent .png, and canonical .svg).

Uses only Python stdlib (+ /usr/bin/sips and /usr/bin/iconutil on macOS for .icns).
Design: B-3a — 11x11 Viridis Ishihara-style dot distribution revealing a geometric "V"
inside an Apple HIG flat-sided continuous squircle (824x824 centered in 1024x1024).
"""
from __future__ import annotations

import math
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

# Exact Viridis colormap stops from src/renderer/colormap.rs
VIRIDIS_STOPS: list[tuple[float, tuple[float, float, float]]] = [
    (0.00, (0.267, 0.005, 0.329)),
    (0.25, (0.229, 0.322, 0.545)),
    (0.50, (0.128, 0.567, 0.551)),
    (0.75, (0.369, 0.789, 0.383)),
    (1.00, (0.993, 0.906, 0.144)),
]

# Exact GUI dark slate palette from src/renderer/ui.rs
SQUIRCLE_BG = (20, 24, 33)       # #141821
SQUIRCLE_BORDER = (42, 52, 70)   # #2A3446

CANVAS_SIZE = 1024
OUTER_WIDTH = 824.0
OUTER_HALF = OUTER_WIDTH * 0.5   # 412.0
INNER_MARGIN = 58.0
INNER_HALF = OUTER_HALF - INNER_MARGIN  # 354.0
CORNER_RATIO = 0.224
CORNER_EXP = 2.25                # Continuous Apple HIG squircle corner shoulder

GRID_N = 11
SEED = 41
V_THRESHOLD = 0.165


def sample_viridis_rgb(t: float) -> tuple[int, int, int]:
    t = max(0.0, min(1.0, t))
    rgb = VIRIDIS_STOPS[-1][1]
    if t <= VIRIDIS_STOPS[0][0]:
        rgb = VIRIDIS_STOPS[0][1]
    else:
        for (t0, c0), (t1, c1) in zip(VIRIDIS_STOPS, VIRIDIS_STOPS[1:]):
            if t <= t1:
                f = 0.0 if abs(t1 - t0) < 1e-6 else (t - t0) / (t1 - t0)
                rgb = (
                    c0[0] + (c1[0] - c0[0]) * f,
                    c0[1] + (c1[1] - c0[1]) * f,
                    c0[2] + (c1[2] - c0[2]) * f,
                )
                break
    return (
        int(round(max(0.0, min(1.0, rgb[0])) * 255)),
        int(round(max(0.0, min(1.0, rgb[1])) * 255)),
        int(round(max(0.0, min(1.0, rgb[2])) * 255)),
    )


def det_noise(r: int, c: int, seed: int) -> float:
    x = math.sin(r * 12.9898 + c * 78.233 + seed * 37.719) * 43758.5453
    return (x - math.floor(x)) * 2.0 - 1.0


def synoptic_wave(u: float, v: float, phase: float = 0.0) -> float:
    val = (
        0.5
        + 0.30 * math.sin(u * math.pi * 1.5 + v * math.pi * 1.0 + phase)
        + 0.22 * math.cos((u - v) * math.pi * 1.6 - phase * 0.6)
    )
    return max(0.0, min(1.0, val))


def point_seg_dist(px: float, py: float, ax: float, ay: float, bx: float, by: float) -> float:
    abx, aby = bx - ax, by - ay
    apx, apy = px - ax, py - ay
    denom = abx * abx + aby * aby
    t = 0.0 if denom < 1e-9 else max(0.0, min(1.0, (apx * abx + apy * aby) / denom))
    return math.hypot(px - (ax + t * abx), py - (ay + t * aby))


def v_distance_norm(x: float, y: float) -> float:
    if y < -0.60:
        return 1.0
    d_left = point_seg_dist(x, y, -0.54, -0.54, 0.0, 0.60)
    d_right = point_seg_dist(x, y, 0.54, -0.54, 0.0, 0.60)
    return min(d_left, d_right)


def rounded_squircle_sdf(dx: float, dy: float, half: float) -> float:
    """Signed distance (in px, negative inside) to the flat-sided Apple continuous squircle."""
    ax, ay = abs(dx), abs(dy)
    r = half * 2.0 * CORNER_RATIO
    inner = half - r
    qx = ax - inner
    qy = ay - inner
    if qx <= 0.0 and qy <= 0.0:
        return max(ax - half, ay - half)
    if qx <= 0.0:
        return ay - half
    if qy <= 0.0:
        return ax - half
    # Smooth superellipse corner shoulder (p = 2.25)
    norm = ((qx / r) ** CORNER_EXP + (qy / r) ** CORNER_EXP) ** (1.0 / CORNER_EXP)
    return (norm - 1.0) * r


def compute_dots(
    outer_width: float = OUTER_WIDTH,
) -> list[tuple[float, float, float, tuple[int, int, int]]]:
    """Return list of (cx, cy, radius, (r, g, b)) in 1024x1024 coordinates."""
    cx0 = cy0 = CANVAS_SIZE * 0.5
    scale_factor = outer_width / OUTER_WIDTH
    outer_half = outer_width * 0.5
    inner_half = outer_half - INNER_MARGIN * scale_factor
    pitch = (2.0 * inner_half) / GRID_N
    base_rad = pitch * 0.435
    check_rad = base_rad * 0.92
    dots: list[tuple[float, float, float, tuple[int, int, int]]] = []

    for r in range(GRID_N):
        for c in range(GRID_N):
            dx = (c - (GRID_N - 1) / 2.0) * pitch
            dy = (r - (GRID_N - 1) / 2.0) * pitch

            # Symmetric containment against concentric inner squircle (omits 4 corner dots)
            dist_o = math.hypot(dx, dy)
            ex = dx + (dx / dist_o) * check_rad if dist_o > 1e-6 else dx
            ey = dy + (dy / dist_o) * check_rad if dist_o > 1e-6 else dy
            if rounded_squircle_sdf(ex, ey, inner_half + 3.0 * scale_factor) > 0.0:
                continue

            nx = dx / inner_half
            ny = dy / inner_half
            d_v = v_distance_norm(nx, ny)
            in_v = d_v <= V_THRESHOLD

            scale = 0.80 + 0.22 * (0.5 + 0.5 * det_noise(r, c, SEED + 19))
            if in_v:
                scale = max(scale, 0.90)
            rad = base_rad * scale

            u_coord = (nx + 1.0) * 0.5
            v_coord = (ny + 1.0) * 0.5
            wave = synoptic_wave(u_coord, v_coord, phase=SEED * 0.8)
            jit = det_noise(r, c, SEED)
            u = max(0.0, min(1.0, wave * 0.48 + (0.5 + jit * 0.45) * 0.52))

            if in_v:
                core = max(0.0, min(1.0, 1.0 - d_v / max(1e-6, V_THRESHOLD)))
                mix = max(0.0, min(1.0, 0.35 * core + 0.65 * u))
                t = 0.58 + mix * (0.99 - 0.58)
            else:
                t = 0.01 + u * (0.35 - 0.01)

            dots.append((cx0 + dx, cy0 + dy, rad, sample_viridis_rgb(t)))

    return dots


def macos_squircle_svg_path(x0: float, y0: float, w: float) -> str:
    def p(ux: float, uy: float) -> str:
        return f"{x0 + ux * w:.2f},{y0 + uy * w:.2f}"

    return " ".join([
        f"M {p(0.32, 0.00)}",
        f"L {p(0.68, 0.00)}",
        f"C {p(0.79, 0.00)} {p(0.840, 0.010)} {p(0.880, 0.032)}",
        f"C {p(0.922, 0.055)} {p(0.945, 0.078)} {p(0.968, 0.120)}",
        f"C {p(0.990, 0.160)} {p(1.00, 0.21)} {p(1.00, 0.32)}",
        f"L {p(1.00, 0.68)}",
        f"C {p(1.00, 0.79)} {p(0.990, 0.840)} {p(0.968, 0.880)}",
        f"C {p(0.945, 0.922)} {p(0.922, 0.945)} {p(0.880, 0.968)}",
        f"C {p(0.840, 0.990)} {p(0.79, 1.00)} {p(0.68, 1.00)}",
        f"L {p(0.32, 1.00)}",
        f"C {p(0.21, 1.00)} {p(0.160, 0.990)} {p(0.120, 0.968)}",
        f"C {p(0.078, 0.945)} {p(0.055, 0.922)} {p(0.032, 0.880)}",
        f"C {p(0.010, 0.840)} {p(0.00, 0.79)} {p(0.00, 0.68)}",
        f"L {p(0.00, 0.32)}",
        f"C {p(0.00, 0.21)} {p(0.010, 0.160)} {p(0.032, 0.120)}",
        f"C {p(0.055, 0.078)} {p(0.078, 0.055)} {p(0.120, 0.032)}",
        f"C {p(0.160, 0.010)} {p(0.21, 0.00)} {p(0.32, 0.00)}",
        "Z",
    ])


def render_svg(out_svg: Path, full_bleed: bool = False) -> None:
    out_svg.parent.mkdir(parents=True, exist_ok=True)
    outer_w = float(CANVAS_SIZE) if full_bleed else OUTER_WIDTH
    x0 = (CANVAS_SIZE - outer_w) * 0.5
    stroke_w = 5 if full_bleed else 4
    inset = stroke_w * 0.5 if full_bleed else 0.0
    sq_d = macos_squircle_svg_path(x0 + inset, x0 + inset, outer_w - 2.0 * inset)
    bg_hex = "#{:02X}{:02X}{:02X}".format(*SQUIRCLE_BG)
    bd_hex = "#{:02X}{:02X}{:02X}".format(*SQUIRCLE_BORDER)

    lines = [
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {CANVAS_SIZE} {CANVAS_SIZE}" width="{CANVAS_SIZE}" height="{CANVAS_SIZE}">',
        f'  <path d="{sq_d}" fill="{bg_hex}" stroke="{bd_hex}" stroke-width="{stroke_w}"/>',
    ]
    for cx, cy, rad, (r, g, b) in compute_dots(outer_width=outer_w):
        lines.append(f'  <circle cx="{cx:.2f}" cy="{cy:.2f}" r="{rad:.2f}" fill="#{r:02X}{g:02X}{b:02X}"/>')
    lines.append("</svg>")
    out_svg.write_text("\n".join(lines) + "\n", encoding="utf-8")


def encode_png_rgba(width: int, height: int, rows: list[bytes]) -> bytes:
    def chunk(tag: bytes, payload: bytes) -> bytes:
        crc = zlib.crc32(tag + payload) & 0xFFFFFFFF
        return struct.pack(">I", len(payload)) + tag + payload + struct.pack(">I", crc)

    raw = b"".join(b"\x00" + row for row in rows)
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(raw, level=6))
        + chunk(b"IEND", b"")
    )


def write_png_rgba(path: Path, width: int, height: int, rows: list[bytes]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(encode_png_rgba(width, height, rows))


def render_master_rows(
    full_bleed: bool = False,
    opaque_square: bool = False,
) -> list[bytes]:
    size = CANVAS_SIZE
    half = size * 0.5
    outer_w = float(CANVAS_SIZE) if full_bleed else OUTER_WIDTH
    outer_half = outer_w * 0.5
    dots = compute_dots(outer_width=outer_w)

    # Pre-index dots by bounding-box scanline for fast pure-Python rasterization
    row_dots: list[list[tuple[float, float, float, tuple[int, int, int]]]] = [[] for _ in range(size)]
    for cx, cy, rad, rgb in dots:
        y_min = max(0, int(math.floor(cy - rad - 2.0)))
        y_max = min(size - 1, int(math.ceil(cy + rad + 2.0)))
        for y in range(y_min, y_max + 1):
            row_dots[y].append((cx, cy, rad, rgb))

    bg_r, bg_g, bg_b = SQUIRCLE_BG
    bd_r, bd_g, bd_b = SQUIRCLE_BORDER
    border_w = 5.0 if full_bleed else 4.0

    rows: list[bytes] = []
    for y in range(size):
        py = y + 0.5
        dy = py - half
        row = bytearray(size * 4)
        active = row_dots[y]

        if not opaque_square and abs(dy) > outer_half + 2.5:
            rows.append(bytes(row))
            continue

        for x in range(size):
            px = x + 0.5
            dx = px - half

            if opaque_square:
                alpha = 255
                r, g, b = bg_r, bg_g, bg_b
            else:
                if abs(dx) > outer_half + 2.5:
                    continue
                sd = rounded_squircle_sdf(dx, dy, outer_half)
                if sd > 1.25:
                    continue
                if sd < -1.0:
                    alpha = 255
                else:
                    alpha = int(round(255.0 * max(0.0, min(1.0, (1.25 - sd) / 2.25))))
                if alpha == 0:
                    continue

                if sd > -border_w:
                    blend = max(0.0, min(1.0, (sd + border_w) / 1.5))
                    r = int(round(bg_r + (bd_r - bg_r) * blend))
                    g = int(round(bg_g + (bd_g - bg_g) * blend))
                    b = int(round(bg_b + (bd_b - bg_b) * blend))
                else:
                    r, g, b = bg_r, bg_g, bg_b

            # Composite antialiased Viridis circles
            for cx, cy, rad, (dr, dg, db) in active:
                ddx = px - cx
                if abs(ddx) > rad + 1.5:
                    continue
                dist = math.hypot(ddx, py - cy)
                if dist < rad - 0.75:
                    r, g, b = dr, dg, db
                    break
                elif dist < rad + 0.75:
                    cov = (rad + 0.75 - dist) / 1.5
                    r = int(round(r + (dr - r) * cov))
                    g = int(round(g + (dg - g) * cov))
                    b = int(round(b + (db - b) * cov))
                    break

            off = x * 4
            row[off] = r
            row[off + 1] = g
            row[off + 2] = b
            row[off + 3] = alpha
        rows.append(bytes(row))

    return rows


def render_master_1024(
    out_png: Path,
    full_bleed: bool = False,
    opaque_square: bool = False,
) -> None:
    rows = render_master_rows(full_bleed=full_bleed, opaque_square=opaque_square)
    write_png_rgba(out_png, CANVAS_SIZE, CANVAS_SIZE, rows)


def downsample_rgba(rows: list[bytes], src_size: int, dst_size: int) -> list[bytes]:
    """Pure-Python premultiplied-alpha box filter downsampler (works on all platforms)."""
    factor = src_size // dst_size
    if factor * dst_size != src_size or factor < 1:
        raise ValueError(f"Unsupported downsample ratio {src_size} -> {dst_size}")
    if factor == 1:
        return list(rows)

    out_rows: list[bytes] = []
    area = float(factor * factor)
    for dy in range(dst_size):
        sy0 = dy * factor
        out_row = bytearray(dst_size * 4)
        for dx in range(dst_size):
            sx0 = dx * factor
            acc_r = 0.0
            acc_g = 0.0
            acc_b = 0.0
            acc_a = 0.0
            for sy in range(sy0, sy0 + factor):
                src_row = rows[sy]
                for sx in range(sx0, sx0 + factor):
                    off = sx * 4
                    a = src_row[off + 3] / 255.0
                    acc_r += src_row[off] * a
                    acc_g += src_row[off + 1] * a
                    acc_b += src_row[off + 2] * a
                    acc_a += a
            avg_a = acc_a / area
            off = dx * 4
            if avg_a > 1e-6:
                out_row[off] = min(255, int(round((acc_r / area) / avg_a)))
                out_row[off + 1] = min(255, int(round((acc_g / area) / avg_a)))
                out_row[off + 2] = min(255, int(round((acc_b / area) / avg_a)))
                out_row[off + 3] = min(255, int(round(avg_a * 255.0)))
        out_rows.append(bytes(out_row))
    return out_rows


def build_windows_ico(output_ico: Path) -> None:
    """Generate multi-resolution Windows .ico (16, 32, 48, 256) using pure Python."""
    master_rows = render_master_rows(full_bleed=True, opaque_square=False)
    # 48px doesn't evenly divide 1024, so compute directly via 3x supersampled 144px or nearest box
    frames: list[tuple[int, bytes]] = []
    for px in (16, 32, 48, 256):
        if CANVAS_SIZE % px == 0:
            sub = downsample_rgba(master_rows, CANVAS_SIZE, px)
        else:
            # Bilinear resize for 48x48 from 256x256 master
            base = downsample_rgba(master_rows, CANVAS_SIZE, 256)
            sub = resize_rgba_bilinear(base, 256, px)
        frames.append((px, encode_png_rgba(px, px, sub)))
    write_ico_from_pngs(output_ico, frames)


def resize_rgba_bilinear(rows: list[bytes], src_size: int, dst_size: int) -> list[bytes]:
    out_rows: list[bytes] = []
    scale = src_size / float(dst_size)
    for dy in range(dst_size):
        sy_f = (dy + 0.5) * scale - 0.5
        y0 = max(0, min(src_size - 1, int(math.floor(sy_f))))
        y1 = max(0, min(src_size - 1, y0 + 1))
        wy = max(0.0, min(1.0, sy_f - y0))
        out_row = bytearray(dst_size * 4)
        for dx in range(dst_size):
            sx_f = (dx + 0.5) * scale - 0.5
            x0 = max(0, min(src_size - 1, int(math.floor(sx_f))))
            x1 = max(0, min(src_size - 1, x0 + 1))
            wx = max(0.0, min(1.0, sx_f - x0))
            p00 = x0 * 4
            p10 = x1 * 4
            weights = [
                (rows[y0], p00, (1.0 - wx) * (1.0 - wy)),
                (rows[y0], p10, wx * (1.0 - wy)),
                (rows[y1], p00, (1.0 - wx) * wy),
                (rows[y1], p10, wx * wy),
            ]
            acc_r = acc_g = acc_b = acc_a = 0.0
            for r_bytes, off, w in weights:
                a = (r_bytes[off + 3] / 255.0) * w
                acc_r += r_bytes[off] * a
                acc_g += r_bytes[off + 1] * a
                acc_b += r_bytes[off + 2] * a
                acc_a += a
            d_off = dx * 4
            if acc_a > 1e-6:
                out_row[d_off] = min(255, int(round(acc_r / acc_a)))
                out_row[d_off + 1] = min(255, int(round(acc_g / acc_a)))
                out_row[d_off + 2] = min(255, int(round(acc_b / acc_a)))
                out_row[d_off + 3] = min(255, int(round(acc_a * 255.0)))
        out_rows.append(bytes(out_row))
    return out_rows


def build_window_icon_rgba(output_rgba: Path) -> None:
    """Generate 32x32 raw RGBA icon bytes (4096 bytes) for winit WindowAttributes::with_window_icon."""
    master_rows = render_master_rows(full_bleed=True, opaque_square=False)
    sub = downsample_rgba(master_rows, CANVAS_SIZE, 32)
    output_rgba.parent.mkdir(parents=True, exist_ok=True)
    output_rgba.write_bytes(b"".join(sub))


def write_ico_from_pngs(output_ico: Path, frames: list[tuple[int, bytes]]) -> None:
    """Pack multiple PNG-compressed frames into a standard multi-resolution .ico file."""
    count = len(frames)
    header = struct.pack("<HHH", 0, 1, count)
    offset = 6 + 16 * count
    entries = bytearray()
    payload = bytearray()
    for px, png_bytes in frames:
        dim = 0 if px >= 256 else px
        entries += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(png_bytes), offset)
        payload += png_bytes
        offset += len(png_bytes)
    output_ico.parent.mkdir(parents=True, exist_ok=True)
    output_ico.write_bytes(header + bytes(entries) + bytes(payload))


def build_web_favicons(out_dir: Path) -> None:
    """Generate modern web favicon set: favicon.svg, favicon.ico (16/32/48), favicon-32x32.png, apple-touch-icon.png."""
    out_dir.mkdir(parents=True, exist_ok=True)
    render_svg(out_dir / "favicon.svg", full_bleed=True)

    with tempfile.TemporaryDirectory(prefix="ncvi_favicon_") as tmp:
        tmp_dir = Path(tmp)
        fb_master = tmp_dir / "fullbleed_1024.png"
        render_master_1024(fb_master, full_bleed=True, opaque_square=False)

        ico_frames: list[tuple[int, bytes]] = []
        for px in (16, 32, 48):
            resized = tmp_dir / f"favicon_{px}.png"
            subprocess.run(
                ["/usr/bin/sips", "-z", str(px), str(px), str(fb_master), "--out", str(resized)],
                check=True,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            ico_frames.append((px, resized.read_bytes()))
            if px == 32:
                shutil.copy2(resized, out_dir / "favicon-32x32.png")

        write_ico_from_pngs(out_dir / "favicon.ico", ico_frames)

        # Apple Touch Icon (180x180 opaque square — iOS applies its own squircle mask)
        touch_master = tmp_dir / "touch_1024.png"
        render_master_1024(touch_master, full_bleed=True, opaque_square=True)
        subprocess.run(
            ["/usr/bin/sips", "-z", "180", "180", str(touch_master), "--out", str(out_dir / "apple-touch-icon.png")],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )


def build_icns(output_icns: Path) -> None:
    output_icns.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="ncvi_icon_") as tmp:
        tmp_dir = Path(tmp)
        master = tmp_dir / "master_1024.png"
        render_master_1024(master)

        iconset = tmp_dir / "AppIcon.iconset"
        iconset.mkdir()
        specs = [
            ("icon_16x16.png", 16),
            ("icon_16x16@2x.png", 32),
            ("icon_32x32.png", 32),
            ("icon_32x32@2x.png", 64),
            ("icon_128x128.png", 128),
            ("icon_128x128@2x.png", 256),
            ("icon_256x256.png", 256),
            ("icon_256x256@2x.png", 512),
            ("icon_512x512.png", 512),
            ("icon_512x512@2x.png", 1024),
        ]
        for filename, px in specs:
            dest = iconset / filename
            if px == 1024:
                shutil.copy2(master, dest)
            else:
                subprocess.run(
                    ["/usr/bin/sips", "-z", str(px), str(px), str(master), "--out", str(dest)],
                    check=True,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
        subprocess.run(
            ["/usr/bin/iconutil", "-c", "icns", str(iconset), "-o", str(output_icns)],
            check=True,
        )


def main() -> None:
    args = sys.argv[1:]
    if len(args) >= 1 and args[0] == "--web-favicons":
        out_dir = Path(args[1]) if len(args) > 1 else Path("assets")
        build_web_favicons(out_dir)
        return

    if "--windows-ico" in args or "--window-icon-rgba" in args:
        i = 0
        while i < len(args):
            if args[i] == "--windows-ico" and i + 1 < len(args):
                build_windows_ico(Path(args[i + 1]))
                i += 2
            elif args[i] == "--window-icon-rgba" and i + 1 < len(args):
                build_window_icon_rgba(Path(args[i + 1]))
                i += 2
            else:
                i += 1
        return

    full_bleed = False
    if "--full-bleed" in args:
        full_bleed = True
        args = [a for a in args if a != "--full-bleed"]

    out = Path(args[0]) if args else Path("dist/AppIcon.icns")
    suffix = out.suffix.lower()
    if suffix == ".svg":
        render_svg(out, full_bleed=full_bleed)
    elif suffix == ".png":
        render_master_1024(out, full_bleed=full_bleed)
    else:
        build_icns(out)


if __name__ == "__main__":
    main()
