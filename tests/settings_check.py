"""Start test copies with chosen settings and read what their windows really do."""
import ctypes as C
import os
import subprocess
import tempfile
import time
from ctypes import wintypes as W

EXE = os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', 'target', 'release', 'glassstat.exe')
DIR = tempfile.mkdtemp(prefix='glassstat-check-')
INI = os.path.join(DIR, 'check.ini')
u = C.WinDLL('user32')
u.SetProcessDPIAware()
u.GetWindowLongPtrW.restype = C.c_ssize_t
u.GetWindowLongPtrW.argtypes = [W.HWND, C.c_int]
u.PostMessageW.argtypes = [W.HWND, W.UINT, W.WPARAM, W.LPARAM]
ENUM = C.WINFUNCTYPE(W.BOOL, W.HWND, W.LPARAM)


def windows(pid):
    out = []

    def one(h, _):
        p = W.DWORD()
        u.GetWindowThreadProcessId(h, C.byref(p))
        name = C.create_unicode_buffer(64)
        u.GetClassNameW(h, name, 64)
        if p.value == pid and u.IsWindowVisible(h):
            out.append((h, name.value))
        return True

    u.EnumWindows(ENUM(one), 0)
    return out


def state(h):
    ex = u.GetWindowLongPtrW(h, -20)
    r = W.RECT()
    u.GetWindowRect(h, C.byref(r))
    alpha, flags, key = W.BYTE(), W.DWORD(), W.DWORD()
    layered = u.GetLayeredWindowAttributes(h, C.byref(key), C.byref(alpha), C.byref(flags))
    bits = {'topmost': 0x8, 'clickthrough': 0x20, 'toolwindow': 0x80, 'noactivate': 0x08000000}
    on = [n for n, b in bits.items() if ex & b]
    return f'{",".join(on):45} at {r.left},{r.top} size {r.right - r.left}x{r.bottom - r.top}' + (
        f' alpha {alpha.value & 255}' if layered else '')


def start(settings):
    open(INI, 'w').write(settings)
    p = subprocess.Popen([EXE], env=dict(os.environ, GLASSSTAT_SETTINGS=INI))
    time.sleep(4)
    found = windows(p.pid)
    return p, (found[0][0] if found else None)


def saved(*keys):
    lines = dict(l.split('=', 1) for l in open(INI).read().splitlines() if '=' in l)
    return {k: lines.get(k) for k in keys}


def run(label, settings):
    p, h = start(settings)
    print(f'{label:28}', state(h) if h else 'NO WINDOW', flush=True)
    p.kill()
    p.wait()


base = 'x=100\ny=300\n'
for glass in ('true', 'false'):
    g = base + f'glass={glass}\n'
    kind = 'glass' if glass == 'true' else 'plain'
    run(f'{kind} default', g)
    run(f'{kind} topmost=false', g + 'topmost=false\n')
    run(f'{kind} click_through=true', g + 'click_through=true\n')
    run(f'{kind} opacity=100', g + 'opacity=100\n')
    run(f'{kind} metrics=cpu', g + 'metrics=cpu\n')
    run(f'{kind} off-screen x', g + 'x=-30000\n')
    for where in ('top-left', 'top', 'bottom-right'):
        run(f'{kind} position={where}', g + f'position={where}\n')
    run(f'{kind} size=2.5 all', g + 'size=2.5\nmetrics=cpu,cpuClock,cpuPower,cpuFan,memory,gpu,gpuClock,gpuPower,gpuFan,disk,network,uptime\ndevices=CPU,RAM,GPU,DISK,NET,Up time\n')
    run(f'{kind} column bottom-right', g + 'shape=column\nposition=bottom-right\n')
    run(f'{kind} saved corner column', g + 'shape=column\nplacement=1.0,1.0,gone-monitor\n')
    run(f'{kind} frosted column', g + 'frosted=true\nshape=column\n')

# a move is saved (the same message a finished drag sends), and a second launch
# turns click-through off; the menu itself has to be tried by hand
p, h = start(base + 'glass=false\nclick_through=true\n')
u.SetWindowPos(h, None, 250, 350, 0, 0, 0x1 | 0x4 | 0x10)
u.PostMessageW(h, 0x0232, 0, 0)
time.sleep(1)
print(f'{"move saved":28}', saved('x', 'y'))
subprocess.run([EXE], env=dict(os.environ, GLASSSTAT_SETTINGS=INI), timeout=20)
time.sleep(2.5)
print(f'{"second launch":28}', saved('click_through'), state(h))
p.kill()
p.wait()


# another always-on-top window laid over the strip: it must come back above
p, h = start(base + 'glass=true\ntopmost=true\n')
r = W.RECT()
u.GetWindowRect(h, C.byref(r))
u.CreateWindowExW.restype = W.HWND
cover = u.CreateWindowExW(0x8 | 0x80 | 0x08000000, 'Static', None, 0x90000000, r.left, r.top, r.right - r.left, r.bottom - r.top, None, None, None, None)
u.GetWindow.restype = W.HWND
u.GetWindow.argtypes = [W.HWND, C.c_uint]


def above(a, b):
    while b:
        b = u.GetWindow(b, 3)  # the window before, i.e. above
        if b == a:
            return True
    return False


msg = W.MSG()
until = time.time() + 3
while time.time() < until:
    while u.PeekMessageW(C.byref(msg), None, 0, 0, 1):
        u.DispatchMessageW(C.byref(msg))
    time.sleep(0.05)
print(f'{"stays on top":28}', 'PASS' if above(h, cover) else 'FAIL')
u.DestroyWindow(W.HWND(cover))
p.kill()
p.wait()


def shot(name, settings):
    open(INI, 'w').write(settings)
    t = time.time()
    subprocess.run([EXE, '--shot', os.path.join(DIR, name)], env=dict(os.environ, GLASSSTAT_SETTINGS=INI), timeout=60)
    return time.time() - t


print('shot, interval 1000 ms: %.1f s' % shot('a.bmp', base))
print('shot, interval 5000 ms: %.1f s' % shot('limits.bmp', base + 'interval_ms=5000\nhigh.cpu=0\ncritical.memory=0\n'))

# switched off, the strip has no window; a second launch brings it back
for glass in ('true', 'false'):
    p, h = start(base + f'glass={glass}\non=false\n')
    # winit keeps a helper window of its own, always 'visible'
    ours = lambda: [c for _, c in windows(p.pid) if c != 'Winit Thread Event Target']
    off = not ours()
    subprocess.run([EXE], env=dict(os.environ, GLASSSTAT_SETTINGS=INI), timeout=30)
    time.sleep(3)
    back = bool(ours()) and saved('on') == {'on': 'true'}
    print(f'{"off and back, glass=" + glass:28}', 'PASS' if off and back else f'FAIL (off {off}, back {back})')
    p.kill()
    p.wait()
