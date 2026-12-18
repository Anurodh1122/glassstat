"""A still, colourful background, physical px: x y w h seconds image.png
(the image tiled at its own size). For comparing renderers frame by frame."""
import ctypes, sys, tkinter as tk
ctypes.WinDLL('user32').SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
x, y, W, H, seconds = (int(a) for a in sys.argv[1:6])
root = tk.Tk(); root.overrideredirect(True)
root.geometry(f'{W}x{H}+{x}+{y}')
c = tk.Canvas(root, width=W, height=H, highlightthickness=0, bg='black')
c.pack()
img = tk.PhotoImage(file=sys.argv[6])
for ty in range(0, H, img.height()):
    for tx in range(0, W, img.width()):
        c.create_image(tx, ty, image=img, anchor='nw')
root.after(seconds * 1000, root.destroy)
root.mainloop()
