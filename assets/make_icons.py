# Draws assets/icon.svg's design (rounded rectangles and linear gradients) without
# extra libraries: 4x4 supersampling per pixel, PNG written with zlib.
import struct, sys, zlib
out = sys.argv[1]
hexc = lambda h: tuple(int(h[i:i + 2], 16) for i in (1, 3, 5))
BG = (0, 0, 256, 256, 48)
TILES = [((28, 28, 116, 200, 10), '#5082c8'), ((152, 28, 76, 108, 10), '#5aaa5a'), ((152, 144, 34, 84, 8), '#c88c3c'),
         ((194, 144, 34, 46, 8), '#c85050'), ((194, 198, 34, 30, 8), '#9664be')]

def inside(x, y, r):
    x0, y0, w, h, rad = r
    if not (x0 <= x <= x0 + w and y0 <= y <= y0 + h):
        return False
    cx = min(max(x, x0 + rad), x0 + w - rad)
    cy = min(max(y, y0 + rad), y0 + h - rad)
    return (x - cx) ** 2 + (y - cy) ** 2 <= rad * rad

def colour(x, y):
    if not inside(x, y, BG):
        return None
    t = y / 256
    top, bot = hexc('#26364a'), hexc('#16202d')
    c = [top[i] + (bot[i] - top[i]) * t for i in range(3)]
    for r, h in TILES:
        if inside(x, y, r):
            c = list(hexc(h))
            # the shade overlay: white 28 % at the top left, clear in the middle, black 28 % at the bottom right
            u = ((x - r[0]) / r[2] + (y - r[1]) / r[3]) / 2
            if u < 0.5:
                a, o = 0.28 * (1 - u / 0.5), 255
            else:
                a, o = 0.28 * (u - 0.5) / 0.5, 0
            c = [v * (1 - a) + o * a for v in c]
            break
    return c

def render(n, ss=4):
    rows = []
    k = 256 / n
    for py in range(n):
        row = bytearray([0])
        for px in range(n):
            acc, cov = [0.0, 0.0, 0.0], 0
            for sy in range(ss):
                for sx in range(ss):
                    c = colour((px + (sx + 0.5) / ss) * k, (py + (sy + 0.5) / ss) * k)
                    if c:
                        cov += 1
                        for i in range(3):
                            acc[i] += c[i]
            if cov:
                row += bytes(round(v / cov) for v in acc) + bytes([round(255 * cov / ss / ss)])
            else:
                row += b'\0\0\0\0'
        rows.append(bytes(row))
    def chunk(t, d):
        return struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t + d) & 0xffffffff)
    return b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', n, n, 8, 6, 0, 0, 0)) + chunk(b'IDAT', zlib.compress(b''.join(rows), 9)) + chunk(b'IEND', b'')

sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
pngs = {s: render(s, 8 if s <= 48 else 4 if s <= 128 else 2) for s in sizes}
open(out + '/icon.png', 'wb').write(pngs[256])
head, entries, data = struct.pack('<HHH', 0, 1, len(sizes)), b'', b''
off = 6 + 16 * len(sizes)
for s in sizes:
    p = pngs[s]
    entries += struct.pack('<BBBBHHII', s % 256, s % 256, 0, 0, 1, 32, len(p), off)
    data += p
    off += len(p)
open(out + '/icon.ico', 'wb').write(head + entries + data)
print({s: len(p) for s, p in pngs.items()})
