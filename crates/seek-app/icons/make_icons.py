"""Render Seek's icon (design magnifier, amber on the panel colour) without dependencies."""
import math, struct, zlib, sys, os

BG = (0x1b, 0x1a, 0x17); BORDER = (0x34, 0x31, 0x2b); AMBER = (0xf2, 0xb3, 0x5a)

def seg_dist(px, py, ax, ay, bx, by):
    dx, dy = bx - ax, by - ay
    t = max(0, min(1, ((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)))
    return math.hypot(px - (ax + t * dx), py - (ay + t * dy))

def render(n):
    ss = 4
    rows = []
    rad = n * 0.22
    for y in range(n):
        row = bytearray()
        for x in range(n):
            acc = [0.0, 0.0, 0.0, 0.0]
            for sy in range(ss):
                for sx in range(ss):
                    px = x + (sx + 0.5) / ss; py = y + (sy + 0.5) / ss
                    # rounded square
                    qx = max(abs(px - n / 2) - (n / 2 - rad), 0); qy = max(abs(py - n / 2) - (n / 2 - rad), 0)
                    d = math.hypot(qx, qy) - rad
                    if d > 0: continue
                    col = BORDER if d > -max(1.0, n / 48) else BG
                    # magnifier in a 24-unit grid, inset
                    g = n / 24 * 0.72; ox = n * 0.14; oy = n * 0.14
                    gx = (px - ox) / g; gy = (py - oy) / g
                    ring = abs(math.hypot(gx - 11, gy - 11) - 7)
                    handle = seg_dist(gx, gy, 16.5, 16.5, 20.5, 20.5)
                    if min(ring, handle) < 1.25: col = AMBER
                    acc[0] += col[0]; acc[1] += col[1]; acc[2] += col[2]; acc[3] += 255
            k = ss * ss
            a = acc[3] / k
            if a == 0: row += b'\0\0\0\0'
            else: row += bytes([int(acc[0] / (acc[3] / 255)), int(acc[1] / (acc[3] / 255)), int(acc[2] / (acc[3] / 255)), int(a)])
        rows.append(bytes(row))
    raw = b''.join(b'\0' + r for r in rows)
    chunk = lambda t, d: struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t + d) & 0xffffffff)
    return b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', n, n, 8, 6, 0, 0, 0)) + chunk(b'IDAT', zlib.compress(raw, 9)) + chunk(b'IEND', b'')

out = os.path.dirname(os.path.abspath(__file__))
pngs = {n: render(n) for n in (16, 24, 32, 48, 64, 128, 256, 512)}
for name, n in [('32x32.png', 32), ('128x128.png', 128), ('128x128@2x.png', 256), ('icon.png', 512)]:
    open(os.path.join(out, name), 'wb').write(pngs[n])
sizes = (16, 24, 32, 48, 64, 128, 256)
ico = struct.pack('<HHH', 0, 1, len(sizes)); off = 6 + 16 * len(sizes); data = b''
for n in sizes:
    p = pngs[n]
    ico += struct.pack('<BBBBHHII', n % 256, n % 256, 0, 0, 1, 32, len(p), off + len(data)); data += p
open(os.path.join(out, 'icon.ico'), 'wb').write(ico + data)
print('icons written')
