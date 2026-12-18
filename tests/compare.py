"""Pixel comparison of the two renderers' --shot frames (stdlib only).
compare.py <raw dir> <out dir>: for each <case>-wgpu.bmp / <case>-d3d11.bmp pair,
writes <case>.png (wgpu | d3d11 | difference x16) and prints max/mean
difference per channel value (0-255) and the share of pixels that differ."""
import os, struct, sys, zlib

def read_bmp(path):
    b = open(path, 'rb').read()
    off, = struct.unpack_from('<I', b, 10)
    w, h = struct.unpack_from('<ii', b, 18)
    bpp, = struct.unpack_from('<H', b, 28)
    assert bpp == 32 and h < 0, 'expects the strip\'s 32-bit top-down BMP'
    h = -h
    rows = [b[off + y * w * 4: off + (y + 1) * w * 4] for y in range(h)]
    return w, h, rows

def write_png(path, w, h, rows):
    raw = b''.join(b'\0' + r for r in rows)
    def chunk(t, d):
        return struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t + d) & 0xffffffff)
    png = b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', w, h, 8, 2, 0, 0, 0))
    png += chunk(b'IDAT', zlib.compress(raw, 9)) + chunk(b'IEND', b'')
    open(path, 'wb').write(png)

def main(raw, out):
    os.makedirs(out, exist_ok=True)
    cases = sorted(f[:-9] for f in os.listdir(raw) if f.endswith('-wgpu.bmp'))
    print('| case | size | max | mean | pixels differing | pixels > 2 |')
    print('|---|---|---|---|---|---|')
    for case in cases:
        other = os.path.join(raw, case + '-d3d11.bmp')
        if not os.path.exists(other):
            continue
        w, h, a = read_bmp(os.path.join(raw, case + '-wgpu.bmp'))
        w2, h2, b = read_bmp(other)
        if (w, h) != (w2, h2):
            print(f'| {case} | sizes differ {w}x{h} vs {w2}x{h2} | | | | |')
            continue
        big = total = differ = over2 = 0
        out_rows = []
        gap = b'\x40\x40\x40' * 8
        for y in range(h):
            ra, rb = a[y], b[y]
            la, lb, ld = bytearray(), bytearray(), bytearray()
            for x in range(w):
                pa, pb = ra[4 * x: 4 * x + 3], rb[4 * x: 4 * x + 3]
                d = [abs(pa[i] - pb[i]) for i in range(3)]
                m = max(d)
                big = max(big, m)
                total += sum(d)
                differ += m > 0
                over2 += m > 2
                la += bytes((pa[2], pa[1], pa[0]))
                lb += bytes((pb[2], pb[1], pb[0]))
                ld += bytes(min(255, v * 16) for v in (d[2], d[1], d[0]))
            out_rows.append(bytes(la) + gap + bytes(lb) + gap + bytes(ld))
        write_png(os.path.join(out, case + '.png'), 3 * w + 16, h, out_rows)
        n = w * h
        print(f'| {case} | {w}x{h} | {big} | {total / (3 * n):.3f} | {100 * differ / n:.2f} % | {100 * over2 / n:.3f} % |')

main(sys.argv[1], sys.argv[2])
