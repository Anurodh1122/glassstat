"""How far what the glass shows is from what is really behind it while it is swung quickly.

python -I tests/drag_lag.py <px per step, comma list> current
Puts a striped window and a test strip on screen; sends no mouse input. 0 px is right.
Other screens: LAG_X, LAG_Y (strip), LAG_W, LAG_H (stripes), physical pixels.
LAG_RENDERER: d3d11 (default) or wgpu."""
import ctypes as C
import os
import random
import subprocess
import sys
import tempfile
import time
import tkinter as tk
from ctypes import wintypes as W

import numpy as np

u, g = C.WinDLL('user32'), C.WinDLL('gdi32')
u.SetProcessDpiAwarenessContext(C.c_void_p(-4))
u.GetDC.restype = W.HDC
g.CreateCompatibleDC.restype = W.HDC
g.CreateDIBSection.restype = W.HBITMAP
g.CreateCompatibleDC.argtypes = [W.HDC]
g.SelectObject.argtypes = [W.HDC, W.HGDIOBJ]
g.BitBlt.argtypes = [W.HDC, C.c_int, C.c_int, C.c_int, C.c_int, W.HDC, C.c_int, C.c_int, W.DWORD]
u.FindWindowExW.restype = W.HWND
u.FindWindowExW.argtypes = [W.HWND, W.HWND, W.LPCWSTR, W.LPCWSTR]
DIR = tempfile.mkdtemp(prefix='glassstat-lag-')
EXE = os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', 'target', 'release', 'glassstat.exe')
X, Y = int(os.environ.get('LAG_X', 300)), int(os.environ.get('LAG_Y', 260))
RW, RH = int(os.environ.get('LAG_W', 1000)), 120
WALL = int(os.environ.get('LAG_H', 700))

root = tk.Tk()
root.overrideredirect(True)
root.geometry(f'{RW}x{WALL}+{X - 150}+{Y - 100}')
canvas = tk.Canvas(root, width=RW, height=WALL, highlightthickness=0)
canvas.pack()
random.seed(3)
x = 0
while x < RW:
    w = random.randint(9, 55)
    canvas.create_rectangle(x, 0, x + w, WALL, width=0, fill=random.choice(['#e33', '#3e3', '#33e', '#ee3', '#3ee', '#e3e', '#fff', '#222']))
    x += w
root.update()
time.sleep(0.5)


class Header(C.Structure):
    _fields_ = [('size', W.DWORD), ('w', W.LONG), ('h', W.LONG), ('planes', W.WORD), ('bits', W.WORD),
                ('rest', W.DWORD * 6)]


g.CreateDIBSection.argtypes = [W.HDC, C.c_void_p, W.UINT, C.c_void_p, W.HANDLE, W.DWORD]
screen = u.GetDC(None)
memory = g.CreateCompatibleDC(screen)
header = Header(40, RW, -RH, 1, 32)
bits = C.c_void_p()
bitmap = g.CreateDIBSection(screen, C.byref(header), 0, C.byref(bits), None, 0)
g.SelectObject(memory, bitmap)
pixels = np.ctypeslib.as_array(C.cast(bits, C.POINTER(C.c_uint8)), (RH, RW, 4))


def window_of(pid):
    h = None
    while True:
        h = u.FindWindowExW(None, h, None, None)
        if not h:
            return None
        p = W.DWORD()
        u.GetWindowThreadProcessId(h, C.byref(p))
        r = W.RECT()
        if p.value == pid and u.IsWindowVisible(h) and u.GetWindowRect(h, C.byref(r)) and r.right - r.left > 100:
            return h


def edges(row):
    d = np.diff(row.astype(float), axis=0).sum(axis=1)
    return d - d.mean()


def measure(sync, pace):
    ini = os.path.join(DIR, 'lag.ini')
    open(ini, 'w').write(f'x={X}\ny={Y}\nshape=column\nfrosted=false\ngraphics={os.environ.get("LAG_GPU", "auto")}\nrenderer={os.environ.get("LAG_RENDERER", "d3d11")}\ndevices=CPU,RAM,GPU\n')
    # flat glass with the dock's usual bend: the dock preset bends the row the probe reads
    dock = os.path.join(DIR, 'dock.txt')
    open(dock, 'w').write('refract = 0.5\nfrost = 0.02\ntint = 0.04\nradius = 1\napple = off\n')
    env = dict(os.environ, WIN_GLASS_SETTINGS=dock, GLASSSTAT_SETTINGS=ini, GLASSSTAT_DRAG_STEPS='700', GLASSSTAT_DRAG_SEEN='1',
               GLASSSTAT_DRAG_PACE=str(pace))
    p = subprocess.Popen([EXE], env=env)
    offsets, started, last_x, moving = [], time.time(), None, 0
    plain = []
    while p.poll() is None and time.time() - started < 25:
        root.update()
        h = window_of(p.pid)
        if not h:
            continue
        r = W.RECT()
        u.GetWindowRect(h, C.byref(r))
        if last_x is not None and r.left != last_x:
            moving = time.time()
        last_x = r.left
        if time.time() - moving > 0.1:
            continue
        top = r.top - 12
        g.BitBlt(memory, 0, 0, RW, RH, screen, X - 150, top, 0x00CC0020)
        u.GetWindowRect(h, C.byref(r))
        width = r.right - r.left
        left = r.left - (X - 150)
        a, b = left + width // 4, left + 3 * width // 4
        if a < 200 or b > RW - 200:
            continue
        outside = pixels[2, :, :3]          # above the window: what is really there
        # the glass starts 6 logical px inside the window: probe just inside it
        row = 12 + round(10.5 * u.GetDpiForWindow(h) / 96)
        inside = pixels[row, a:b, :3]       # near the top of the glass, clear of text
        # glass is tinted: a row just like the background is not looking at glass
        plain.append(float(np.abs(inside.astype(int) - outside[a:b].astype(int)).mean()) < 3)
        ie = edges(inside)
        if np.abs(ie).sum() < 500:
            continue
        scores = [float(np.dot(ie, edges(outside[a + s:b + s])) / (np.linalg.norm(edges(outside[a + s:b + s])) + 1e-6)) for s in range(-198, 199, 1)]
        offsets.append(int(np.argmax(scores)) - 198)
    if p.poll() is None:
        p.kill()
    o = np.abs(np.array(offsets)) if offsets else np.array([-1])
    if len(offsets) < 50:
        print(f'INVALID: only {len(offsets)} frames measured')
        return
    if plain and np.mean(plain) > 0.5:
        print('INVALID: the probe is not on the glass')
        return
    print(f'{sync or "current":14} pace {pace:2}px  frames {len(offsets):3}  off by: median {np.median(o):4.0f}px  90% under {np.percentile(o, 90):4.0f}px  '
          f'aligned(<=2px) {100 * (o <= 2).mean():3.0f}%', flush=True)


for pace in (int(a) for a in sys.argv[1].split(',')):
    for sync in sys.argv[2].split(','):
        measure('' if sync == 'current' else sync, pace)
        time.sleep(0.5)
root.destroy()
