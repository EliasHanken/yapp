# The app's icon

A pixel speech bubble, orange `#FF5A1F`, with a Y in near-black `#111113` that is also a
face. Nothing is behind it, so the taskbar shows through. YAPP is a working codename, and so
this is a working logo.

| File | For |
|---|---|
| `yapp.svg` | The icon, 64 px and up; the Linux AppImage's icon |
| `yapp-small.svg` | 16 and 32 px, drawn on a 16 px grid so every edge is sharp |
| `yapp-20.svg`, `yapp-24.svg` | 20 and 40 px, and 24 and 48 px, the same on their own grids |
| `yapp.ico` | Windows: those drawings at 16, 20, 24, 32, 40, 48, 64 and 256 px |
| `yapp.rc` | Puts `yapp.ico` into the Windows program (`build.rs`) |

After changing a drawing, make `yapp.ico` again from PNGs of each size. The sizes up to 64
are plain bitmaps and only 256 is a PNG, as Windows' own icons are.
