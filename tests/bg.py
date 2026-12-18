"""Background behind the strip, physical px: x y w h seconds mode (stripes|colour|black)."""
import ctypes, sys, tkinter as tk
ctypes.WinDLL('user32').SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
x, y, W, H, seconds = (int(a) for a in sys.argv[1:6])
mode = sys.argv[6]
root = tk.Tk(); root.overrideredirect(True); root.attributes('-topmost', True)  # over other apps; the bench puts the strip back on top
root.geometry(f'{W}x{H}+{x}+{y}')
c = tk.Canvas(root, width=W, height=H, highlightthickness=0, bg={'black': '#000000', 'colour': '#3a6ea5'}.get(mode, 'black'))
c.pack()
if mode == 'stripes':
    colours = ['#e33', '#3e3', '#33e', '#ee3', '#3ee', '#e3e', '#fff']
    n = W // 40 + 3
    bars = [c.create_rectangle(i * 40, 0, i * 40 + 20, H, fill=colours[i % 7], width=0) for i in range(n)]
    def step():
        for b in bars:
            c.move(b, 4, 0)
            if c.coords(b)[0] >= W:
                c.move(b, -40 * n, 0)
        root.after(16, step)
    step()
root.after(seconds * 1000, root.destroy)
root.mainloop()

