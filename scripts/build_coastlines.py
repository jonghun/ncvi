#!/usr/bin/env python3
"""Build multi-resolution Natural Earth coastline + major lake binary asset.

Data source: Natural Earth (https://www.naturalearthdata.com/), Public Domain (CC0).
Outputs assets/coastlines.bin in little-endian NCVICOST v1 format.
"""

from __future__ import annotations

import json
import math
import pathlib
import shutil
import ssl
import struct
import subprocess
import tempfile
import urllib.request

BASE_URL = "https://raw.githubusercontent.com/nvkelso/natural-earth-vector/master/geojson"
QUANT_SCALE = 10_000  # 1e-4 deg (~11 m)
MAX_DELTA_Q = 32_000  # fits signed i16
MAX_CHUNK_VERTS = 96
MAX_SEG_DEG = 0.85

# (lod_name, coastline_file, lakes_file, max_lake_scalerank, rdp_epsilon_deg)
LOD_SPECS = [
    ("low", "ne_110m_coastline.geojson", "ne_110m_lakes.geojson", 2, 0.0),
    ("med", "ne_50m_coastline.geojson", "ne_50m_lakes.geojson", 3, 0.004),
    ("high", "ne_10m_coastline.geojson", "ne_10m_lakes.geojson", 4, 0.0018),
]


def fetch_geojson(cache_dir: pathlib.Path, filename: str) -> dict:
    local = cache_dir / filename
    if not local.exists():
        url = f"{BASE_URL}/{filename}"
        if shutil.which("curl"):
            subprocess.run(["curl", "-fsSL", "-o", str(local), url], check=True)
        else:
            cafile = "/etc/ssl/cert.pem" if pathlib.Path("/etc/ssl/cert.pem").exists() else None
            ctx = ssl.create_default_context(cafile=cafile)
            req = urllib.request.Request(url, headers={"User-Agent": "ncvi-coastline-builder/1.0"})
            with urllib.request.urlopen(req, timeout=60, context=ctx) as resp:
                local.write_bytes(resp.read())
    return json.loads(local.read_text(encoding="utf-8"))


def rdp_simplify(points: list[tuple[float, float]], eps: float) -> list[tuple[float, float]]:
    if eps <= 0.0 or len(points) <= 2:
        return points
    eps_sq = eps * eps
    keep = bytearray(len(points))
    keep[0] = 1
    keep[-1] = 1
    stack = [(0, len(points) - 1)]
    while stack:
        i0, i1 = stack.pop()
        if i1 - i0 <= 1:
            continue
        x0, y0 = points[i0]
        x1, y1 = points[i1]
        dx = x1 - x0
        dy = y1 - y0
        seg_len_sq = dx * dx + dy * dy
        max_dist_sq = -1.0
        max_idx = -1
        for idx in range(i0 + 1, i1):
            px, py = points[idx]
            if seg_len_sq <= 1e-18:
                dist_sq = (px - x0) ** 2 + (py - y0) ** 2
            else:
                t = ((px - x0) * dx + (py - y0) * dy) / seg_len_sq
                if t < 0.0:
                    t = 0.0
                elif t > 1.0:
                    t = 1.0
                proj_x = x0 + t * dx
                proj_y = y0 + t * dy
                dist_sq = (px - proj_x) ** 2 + (py - proj_y) ** 2
            if dist_sq > max_dist_sq:
                max_dist_sq = dist_sq
                max_idx = idx
        if max_dist_sq > eps_sq and max_idx != -1:
            keep[max_idx] = 1
            stack.append((i0, max_idx))
            stack.append((max_idx, i1))
    return [pt for pt, k in zip(points, keep) if k]


def split_antimeridian(
    raw_coords: list[list[float]],
) -> list[list[tuple[float, float]]]:
    if len(raw_coords) < 2:
        return []
    polylines: list[list[tuple[float, float]]] = []
    cur: list[tuple[float, float]] = []

    def clamp_lon_lat(lon: float, lat: float) -> tuple[float, float]:
        lon = max(-180.0, min(180.0, float(lon)))
        lat = max(-90.0, min(90.0, float(lat)))
        return (lon, lat)

    prev = clamp_lon_lat(raw_coords[0][0], raw_coords[0][1])
    cur.append(prev)

    for c in raw_coords[1:]:
        nxt = clamp_lon_lat(c[0], c[1])
        dlon = nxt[0] - prev[0]
        if abs(dlon) > 180.0:
            if prev[0] >= 0.0 and nxt[0] < 0.0:
                rem1 = 180.0 - prev[0]
                rem2 = nxt[0] + 180.0
                total = rem1 + rem2
                cross_lat = prev[1] + (nxt[1] - prev[1]) * (rem1 / total) if total > 1e-12 else prev[1]
                cur.append((180.0, cross_lat))
                if len(cur) >= 2:
                    polylines.append(cur)
                cur = [(-180.0, cross_lat), nxt]
            else:
                rem1 = prev[0] + 180.0
                rem2 = 180.0 - nxt[0]
                total = rem1 + rem2
                cross_lat = prev[1] + (nxt[1] - prev[1]) * (rem1 / total) if total > 1e-12 else prev[1]
                cur.append((-180.0, cross_lat))
                if len(cur) >= 2:
                    polylines.append(cur)
                cur = [(180.0, cross_lat), nxt]
        else:
            cur.append(nxt)
        prev = nxt

    if len(cur) >= 2:
        polylines.append(cur)
    return polylines


def subdivide_polyline(
    points: list[tuple[float, float]],
) -> list[tuple[float, float]]:
    if len(points) < 2:
        return points
    out = [points[0]]
    for p0, p1 in zip(points, points[1:]):
        dx = p1[0] - p0[0]
        dy = p1[1] - p0[1]
        span = max(abs(dx), abs(dy))
        steps = max(1, int(math.ceil(span / MAX_SEG_DEG)))
        for s in range(1, steps + 1):
            frac = s / steps
            out.append((p0[0] + dx * frac, p0[1] + dy * frac))
    return out


def extract_feature_lines(geojson: dict, max_scalerank: int | None) -> list[list[list[float]]]:
    lines: list[list[list[float]]] = []
    for feat in geojson.get("features", []):
        props = feat.get("properties") or {}
        if max_scalerank is not None:
            sr = props.get("scalerank")
            if sr is not None and int(sr) > max_scalerank:
                continue
        geom = feat.get("geometry") or {}
        gtype = geom.get("type")
        coords = geom.get("coordinates") or []
        if gtype == "LineString":
            lines.append(coords)
        elif gtype == "MultiLineString":
            lines.extend(coords)
        elif gtype == "Polygon":
            lines.extend(coords)
        elif gtype == "MultiPolygon":
            for poly in coords:
                lines.extend(poly)
    return lines


def encode_lod(
    raw_lines: list[list[list[float]]],
    rdp_eps: float,
) -> tuple[bytes, bytes, int, int]:
    meta_buf = bytearray()
    data_buf = bytearray()
    chunk_count = 0
    total_verts = 0

    for raw in raw_lines:
        for poly in split_antimeridian(raw):
            simplified = subdivide_polyline(rdp_simplify(poly, rdp_eps))
            if len(simplified) < 2:
                continue
            qpts: list[tuple[int, int]] = []
            for lon, lat in simplified:
                qlon = int(round(lon * QUANT_SCALE))
                qlat = int(round(lat * QUANT_SCALE))
                if not qpts or qpts[-1] != (qlon, qlat):
                    qpts.append((qlon, qlat))
            if len(qpts) < 2:
                continue

            idx = 0
            while idx < len(qpts) - 1:
                chunk = [qpts[idx]]
                j = idx + 1
                while j < len(qpts) and len(chunk) < MAX_CHUNK_VERTS:
                    dlon = qpts[j][0] - chunk[-1][0]
                    dlat = qpts[j][1] - chunk[-1][1]
                    if abs(dlon) > MAX_DELTA_Q or abs(dlat) > MAX_DELTA_Q:
                        break
                    chunk.append(qpts[j])
                    j += 1
                if len(chunk) < 2:
                    idx += 1
                    continue

                lons = [p[0] for p in chunk]
                lats = [p[1] for p in chunk]
                data_offset = len(data_buf)
                data_buf.extend(struct.pack("<ii", chunk[0][0], chunk[0][1]))
                for k in range(1, len(chunk)):
                    dlon = chunk[k][0] - chunk[k - 1][0]
                    dlat = chunk[k][1] - chunk[k - 1][1]
                    data_buf.extend(struct.pack("<hh", dlon, dlat))

                meta_buf.extend(
                    struct.pack(
                        "<iiiiIH H",
                        min(lons),
                        min(lats),
                        max(lons),
                        max(lats),
                        data_offset,
                        len(chunk),
                        0,
                    )
                )
                chunk_count += 1
                total_verts += len(chunk)
                idx = j - 1

    return bytes(meta_buf), bytes(data_buf), chunk_count, total_verts


def main() -> None:
    repo_root = pathlib.Path(__file__).resolve().parent.parent
    out_path = repo_root / "assets" / "coastlines.bin"
    out_path.parent.mkdir(parents=True, exist_ok=True)

    lod_blobs: list[tuple[str, bytes, bytes, int, int]] = []
    with tempfile.TemporaryDirectory(prefix="ncvi_ne_") as tmp:
        cache_dir = pathlib.Path(tmp)
        for lod_name, coast_file, lake_file, max_sr, eps in LOD_SPECS:
            coast_gj = fetch_geojson(cache_dir, coast_file)
            lake_gj = fetch_geojson(cache_dir, lake_file)
            raw_lines = extract_feature_lines(coast_gj, None)
            raw_lines.extend(extract_feature_lines(lake_gj, max_sr))
            meta_b, data_b, n_chunks, n_verts = encode_lod(raw_lines, eps)
            lod_blobs.append((lod_name, meta_b, data_b, n_chunks, n_verts))

    # Header: magic(8) + version(u32) + quant_scale(u32) + 3 * (meta_off, chunk_count, data_off, data_len)
    header_size = 16 + len(lod_blobs) * 16
    cursor = header_size
    dir_entries = []
    payload = bytearray()

    for lod_name, meta_b, data_b, n_chunks, n_verts in lod_blobs:
        meta_off = cursor
        payload.extend(meta_b)
        cursor += len(meta_b)
        data_off = cursor
        payload.extend(data_b)
        cursor += len(data_b)
        dir_entries.append((meta_off, n_chunks, data_off, len(data_b)))
        print(
            f"LOD {lod_name:4s}: {n_chunks:5d} chunks, {n_verts:7d} vertices, "
            f"{(len(meta_b) + len(data_b)) / 1024.0:6.1f} KiB"
        )

    out = bytearray()
    out.extend(b"NCVICOST")
    out.extend(struct.pack("<II", 1, QUANT_SCALE))
    for meta_off, n_chunks, data_off, data_len in dir_entries:
        out.extend(struct.pack("<IIII", meta_off, n_chunks, data_off, data_len))
    out.extend(payload)

    out_path.write_bytes(out)
    print(f"Wrote {out_path} ({len(out) / 1024.0:.1f} KiB)")


if __name__ == "__main__":
    main()
