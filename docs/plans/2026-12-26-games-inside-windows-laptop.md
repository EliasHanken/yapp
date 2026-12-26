# Try it on your laptop: a page inside another program's window

This is a test program, not YAPP. It shows whether games can later play inside YAPP on Windows. About 10 minutes.

**You need:** a laptop with Windows 11, plugged in. Windows 10 may work, but nobody has tried it. The web view must be there:
Settings → Apps → Installed apps → "Microsoft Edge WebView2 Runtime", version 158 or newer. Windows 11 has it already.

**What it does on your computer**

- It opens a window of its own with a test page inside. The page comes from the program, not from the internet.
- First it **moves your pointer and presses keys by itself** for a minute or two. Save your work, close other
  windows, and don't touch anything until it's done.
- The web view keeps its own files in a folder `yapp-inside-trial-…` in your temporary folder while it runs.
- It writes one folder, `game-trial`, beside itself. It has the answers and a few pictures. The pictures show the part of the
  screen where the test window is, so anything lying over it would be in them. Look before you send them.
- It installs nothing, starts nothing with Windows, needs no administrator, and sends nothing to us.

**It isn't signed,** so Windows can't tell who made it, and SmartScreen will say so. Only run it if somebody you know from
the project gave you the file themselves. Compare its fingerprint with the one they give you, in PowerShell:
`Get-FileHash .\inside_windows.exe`. If it's another, or your virus scanner stops it, don't run it: tell us.

**Steps**

1. Make a new folder, for example `Downloads\yapp-trial`, and put `inside_windows.exe` in it.
2. Open that folder, right-click in it, and choose **Open in Terminal**.
3. Type `.\inside_windows.exe`, press Enter and take your hands off. It tests for a minute or two. If SmartScreen
   stops it, the button is under **More info**.
4. When the terminal shows no new lines any more, the window stays open and is yours. Click in the page, type, turn the wheel, and
   make the window larger. Does anything lag, flicker or look blurred? Close it.
5. In Settings → System → Display, set the scale to 125 % or 150 % if it isn't already. Rename `answers.txt` (the next
   run writes over it), and do steps 3 and 4 again. Then set the scale back.
6. If you have a second screen with another scale, drag the window over there. Is it still sharp?

**Send back:** `answers.txt` from both times, what you saw in steps 4 to 6, and the name of your graphics card (Task
Manager → Performance → GPU).

**Remove it:** close the window and delete the folder. Then press Windows+R, type `%TEMP%`, and delete any
`yapp-inside-trial-…` that is still there. If Windows says it's in use, wait ten seconds.
