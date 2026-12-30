#!/usr/bin/env python3
"""Generate clean, flat, anti-AI-slop Damla icons for Tauri and the MV3 extension.

Design:
- Flat solid Damla accent blue (#2563EB) rounded tile (zero gradients, zero shadows).
- Pure white (#FFFFFF) geometric water droplet centered optically.
- 4x supersampled rendering downsampled with Lanczos for razor-sharp edges.
"""

from __future__ import annotations

import math
import pathlib
import sys
from PIL import Image, ImageDraw

ACCENT_BLUE = (37, 99, 235, 255)  # #2563EB
PURE_WHITE = (255, 255, 255, 255)  # #FFFFFF
TRANSPARENT = (0, 0, 0, 0)


def cubic_bezier(
    p0: tuple[float, float],
    p1: tuple[float, float],
    p2: tuple[float, float],
    p3: tuple[float, float],
    steps: int = 96,
) -> list[tuple[float, float]]:
    pts: list[tuple[float, float]] = []
    for i in range(steps + 1):
        t = i / steps
        mt = 1.0 - t
        x = (
            mt**3 * p0[0]
            + 3 * mt**2 * t * p1[0]
            + 3 * mt * t**2 * p2[0]
            + t**3 * p3[0]
        )
        y = (
            mt**3 * p0[1]
            + 3 * mt**2 * t * p1[1]
            + 3 * mt * t**2 * p2[1]
            + t**3 * p3[1]
        )
        pts.append((x, y))
    return pts


def build_droplet_polygon(
    cx: float,
    cy: float,
    scale: float,
) -> list[tuple[float, float]]:
    """Construct a smooth geometric teardrop using symmetric cubic Bezier + circular base."""
    # Coordinates normalized in [-1, 1] around droplet optical center
    top = (0.0, -0.92)
    right_mid = (0.64, 0.24)
    bottom = (0.0, 0.88)
    left_mid = (-0.64, 0.24)

    seg1 = cubic_bezier(top, (0.05, -0.62), (0.64, -0.14), right_mid, steps=120)
    seg2 = cubic_bezier(right_mid, (0.64, 0.61), (0.36, 0.88), bottom, steps=120)
    seg3 = cubic_bezier(bottom, (-0.36, 0.88), (-0.64, 0.61), left_mid, steps=120)
    seg4 = cubic_bezier(left_mid, (-0.64, -0.14), (-0.05, -0.62), top, steps=120)

    raw = seg1[:-1] + seg2[:-1] + seg3[:-1] + seg4[:-1]
    return [(cx + x * scale, cy + y * scale) for x, y in raw]


def render_damla_icon(size: int, *, padding_ratio: float = 0.06, droplet_ratio: float = 0.31) -> Image.Image:
    ss = 4 if size <= 512 else 2
    canvas_size = size * ss
    img = Image.new("RGBA", (canvas_size, canvas_size), TRANSPARENT)
    draw = ImageDraw.Draw(img)

    pad = round(canvas_size * padding_ratio)
    box = [pad, pad, canvas_size - pad - 1, canvas_size - pad - 1]
    tile_w = box[2] - box[0] + 1
    radius = round(tile_w * 0.22)

    draw.rounded_rectangle(box, radius=radius, fill=ACCENT_BLUE)

    cx = (box[0] + box[2]) / 2.0
    cy = (box[1] + box[3]) / 2.0 + tile_w * 0.015
    droplet_pts = build_droplet_polygon(cx, cy, tile_w * droplet_ratio)
    draw.polygon(droplet_pts, fill=PURE_WHITE)

    return img.resize((size, size), Image.Resampling.LANCZOS)


def main() -> int:
    repo_root = pathlib.Path(__file__).resolve().parent.parent
    app_icons_dir = repo_root / "crates" / "damla-app" / "icons"
    ext_icons_dir = repo_root / "extension" / "icons"
    app_icons_dir.mkdir(parents=True, exist_ok=True)
    ext_icons_dir.mkdir(parents=True, exist_ok=True)

    # Master 1024x1024 icon for Tauri
    master = render_damla_icon(1024, padding_ratio=0.06, droplet_ratio=0.31)
    master.save(app_icons_dir / "icon.png", format="PNG", optimize=True)

    # Standard PNG sizes for Tauri (Linux, Windows Store, Tray)
    tauri_pngs = {
        "32x32.png": (32, 0.04, 0.33),
        "128x128.png": (128, 0.06, 0.31),
        "128x128@2x.png": (256, 0.06, 0.31),
        "StoreLogo.png": (50, 0.05, 0.32),
        "Square30x30Logo.png": (30, 0.04, 0.33),
        "Square44x44Logo.png": (44, 0.05, 0.32),
        "Square71x71Logo.png": (71, 0.06, 0.31),
        "Square89x89Logo.png": (89, 0.06, 0.31),
        "Square107x107Logo.png": (107, 0.06, 0.31),
        "Square142x142Logo.png": (142, 0.06, 0.31),
        "Square150x150Logo.png": (150, 0.06, 0.31),
        "Square284x284Logo.png": (284, 0.06, 0.31),
        "Square310x310Logo.png": (310, 0.06, 0.31),
    }
    for filename, (sz, pad, drop) in tauri_pngs.items():
        render_damla_icon(sz, padding_ratio=pad, droplet_ratio=drop).save(
            app_icons_dir / filename, format="PNG", optimize=True
        )

    # Multi-resolution Windows icon.ico (16, 24, 32, 48, 64, 128, 256)
    ico_sizes = [16, 24, 32, 48, 64, 128, 256]
    ico_base = render_damla_icon(256, padding_ratio=0.05, droplet_ratio=0.32)
    ico_base.save(
        app_icons_dir / "icon.ico",
        format="ICO",
        sizes=[(s, s) for s in ico_sizes],
    )

    # Extension MV3 icons (16, 32, 48, 128) — tighter padding for toolbar legibility
    ext_specs = {
        "icon-16.png": (16, 0.02, 0.35),
        "icon-32.png": (32, 0.04, 0.33),
        "icon-48.png": (48, 0.05, 0.32),
        "icon-128.png": (128, 0.06, 0.31),
    }
    for filename, (sz, pad, drop) in ext_specs.items():
        render_damla_icon(sz, padding_ratio=pad, droplet_ratio=drop).save(
            ext_icons_dir / filename, format="PNG", optimize=True
        )

    print(f"Generated Damla icons in {app_icons_dir} and {ext_icons_dir}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
