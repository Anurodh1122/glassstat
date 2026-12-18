"""Medians per case from tests/bench.ps1 output: summary.py <bench log>."""
import re, statistics, sys
from collections import defaultdict

rows = defaultdict(list)
cur = None
for line in open(sys.argv[1], encoding='utf-8', errors='replace'):
    m = re.match(r'== (\S+) (\S+) (\S+) (\S+) #\d+ (\S+) : cpu ([\d.]+)%, private ([\d,]+) MB, handles (\d+).*bg covers=(\w+).*centre-owner-is-strip=(\w+)', line)
    if m:
        scr, shape, gpu, rend, scene, cpu, mem, h, cov, cen = m.groups()
        cur = dict(cpu=float(cpu), mem=int(mem.replace(',', '')), valid=cov == 'True' and cen == 'True', nv=None, draws=None)
        rows[(scr, shape, gpu, scene, rend)].append(cur)
        continue
    if cur is None:
        continue
    m = re.search(r'nvidia-smi: \d+ %, ([\d.]+) W', line)
    if m and cur['nv'] is None:
        cur['nv'] = float(m.group(1))
    m = re.search(r'stage draw\+present: (\d+)/s', line)
    if m:
        cur['draws'] = int(m.group(1))

print('| screen, shape, GPU, scene | d3d11 CPU % | wgpu CPU % | d3d11 MB | wgpu MB | draws/s d3d11 / wgpu | NVIDIA W d3d11 / wgpu | valid runs |')
print('|---|---|---|---|---|---|---|---|')
keys = sorted({k[:4] for k in rows})
for k in keys:
    a, b = rows.get(k + ('d3d11',), []), rows.get(k + ('wgpu',), [])
    med = lambda rs, f: statistics.median([r[f] for r in rs if r[f] is not None]) if any(r[f] is not None for r in rs) else float('nan')
    cpus = lambda rs: '/'.join(f"{r['cpu']:.1f}" for r in rs)
    print(f"| {' '.join(k)} | {med(a, 'cpu'):.1f} ({cpus(a)}) | {med(b, 'cpu'):.1f} ({cpus(b)}) | {med(a, 'mem'):.0f} | {med(b, 'mem'):.0f} | "
          f"{med(a, 'draws'):.0f} / {med(b, 'draws'):.0f} | {med(a, 'nv'):.1f} / {med(b, 'nv'):.1f} | "
          f"{sum(r['valid'] for r in a)}/{len(a)}, {sum(r['valid'] for r in b)}/{len(b)} |")
