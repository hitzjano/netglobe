#!/usr/bin/env python3
"""Turn Natural Earth GeoJSON (public domain) into the compact files in assets/.

Usage: tools/prepare_map.py <dir with ne_*.geojson>
Source: https://github.com/nvkelso/natural-earth-vector/tree/master/geojson
Needs: ne_110m_admin_0_countries, ne_50m_admin_0_countries, ne_10m_populated_places_simple

assets/relief.png is the brightness of NASA's Blue Marble (December, with topography and bathymetry), made with
  convert world.topo.bathy.200412.3x5400x2700.jpg -resize 2048x1024! -grayscale Average -depth 8 relief.png
from https://assets.science.nasa.gov/content/dam/science/esd/eo/images/bmng/bmng-topography-bathymetry/december/

Map format, little endian:
  u16 countries; each: u8 name length, name, i16 label lon, i16 label lat, u8 min label zoom * 10,
  u16 polygons; each: u16 rings; each: u16 points; each: i16 lon, i16 lat
Longitudes are scaled by 32767/180, latitudes by 32767/90.
"""
import json
import pathlib
import struct
import sys

src = pathlib.Path(sys.argv[1])
out = pathlib.Path(__file__).resolve().parent.parent / "assets"


def quantise(lon, lat):
    clamp = lambda v: max(-32767, min(32767, round(v)))
    return clamp(lon / 180 * 32767), clamp(lat / 90 * 32767)


def countries(name, target):
    features = json.loads((src / name).read_text())["features"]
    blob = bytearray(struct.pack("<H", len(features)))
    for f in features:
        p, g = f["properties"], f["geometry"]
        label = p["NAME"].encode()
        blob += struct.pack("<B", len(label)) + label
        blob += struct.pack("<hhB", *quantise(p["LABEL_X"], p["LABEL_Y"]), min(255, round(p["MIN_LABEL"] * 10)))
        polygons = g["coordinates"] if g["type"] == "MultiPolygon" else [g["coordinates"]]
        blob += struct.pack("<H", len(polygons))
        for polygon in polygons:
            rings = []
            for ring in polygon:
                points = []
                for lon, lat, *_ in ring:
                    q = quantise(lon, lat)
                    if not points or points[-1] != q:
                        points.append(q)
                if len(points) > 1 and points[0] == points[-1]:
                    points.pop()
                rings.append(points)
            blob += struct.pack("<H", len(rings))
            for points in rings:
                blob += struct.pack("<H", len(points))
                for q in points:
                    blob += struct.pack("<hh", *q)
    (out / target).write_bytes(blob)


def cities():
    rows = []
    for f in json.loads((src / "ne_10m_populated_places_simple.geojson").read_text())["features"]:
        p = f["properties"]
        if p["adm0name"] == "Antarctica":
            continue
        rows.append((p["adm0name"], p["name"], p["latitude"], p["longitude"], max(0, p["pop_max"]), p["scalerank"]))
    rows.sort(key=lambda r: (r[0], -r[4]))
    text = "".join(f"{c}\t{n}\t{lat:.3f}\t{lon:.3f}\t{pop}\t{rank}\n" for c, n, lat, lon, pop, rank in rows)
    (out / "cities.tsv").write_text(text, encoding="utf-8")


countries("ne_110m_admin_0_countries.geojson", "world_110m.bin")
countries("ne_50m_admin_0_countries.geojson", "world_50m.bin")
cities()
