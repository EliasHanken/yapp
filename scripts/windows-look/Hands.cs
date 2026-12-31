// The mouse, the keys and the windows of Windows, for look.ps1. PowerShell compiles it as it starts.
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.Drawing;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public sealed class Shown
{
    public IntPtr Handle { get; set; }
    public int Process { get; set; }
    public string Title { get; set; }
    public string Class { get; set; }
}

public static class Hands
{
    delegate bool Each(IntPtr window, IntPtr data);

    [StructLayout(LayoutKind.Sequential)]
    struct Rect { public int Left, Top, Right, Bottom; }

    [StructLayout(LayoutKind.Sequential)]
    struct Spot { public int X, Y; }

    [StructLayout(LayoutKind.Sequential)]
    struct MouseInput { public int X, Y, Data; public uint Flags, Time; public IntPtr Extra; }

    [StructLayout(LayoutKind.Sequential)]
    struct KeyInput { public ushort Key, Scan; public uint Flags, Time; public IntPtr Extra; }

    [StructLayout(LayoutKind.Explicit)]
    struct Either { [FieldOffset(0)] public MouseInput Mouse; [FieldOffset(0)] public KeyInput Key; }

    [StructLayout(LayoutKind.Sequential)]
    struct Input { public uint Type; public Either It; }

    // DEVMODEW, as far as a display's size goes.
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct Mode
    {
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string Device;
        public ushort Spec, Driver, Size, Extra;
        public uint Fields;
        public int X, Y;
        public uint Orientation, FixedOutput;
        public short Color, Duplex, YResolution, TTOption, Collate;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string Form;
        public ushort LogPixels;
        public uint BitsPerPixel, Width, Height, Flags, Frequency;
        public uint IcmMethod, IcmIntent, Media, Dither, Reserved1, Reserved2, PanningWidth, PanningHeight;
    }

    [DllImport("user32")] static extern bool EnumWindows(Each each, IntPtr data);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32")] static extern bool IsIconic(IntPtr window);
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr window, out int process);
    [DllImport("user32", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr window, StringBuilder text, int most);
    [DllImport("user32", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr window, StringBuilder text, int most);
    [DllImport("user32")] static extern bool GetWindowRect(IntPtr window, out Rect at);
    [DllImport("user32")] static extern bool GetClientRect(IntPtr window, out Rect at);
    [DllImport("user32")] static extern bool ClientToScreen(IntPtr window, ref Spot at);
    [DllImport("user32")] static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int width, int height, uint flags);
    [DllImport("user32")] static extern bool ShowWindow(IntPtr window, int how);
    [DllImport("user32")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32")] static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32")] static extern IntPtr WindowFromPoint(Spot at);
    [DllImport("user32")] static extern IntPtr GetAncestor(IntPtr window, uint which);
    [DllImport("user32")] static extern bool PostMessageW(IntPtr window, uint message, IntPtr w, IntPtr l);
    [DllImport("user32")] static extern bool SetCursorPos(int x, int y);
    [DllImport("user32", SetLastError = true)] static extern uint SendInput(uint count, Input[] inputs, int size);
    [DllImport("user32", CharSet = CharSet.Unicode)] static extern short VkKeyScanW(char letter);
    [DllImport("user32")] static extern uint MapVirtualKeyW(uint key, uint how);
    [DllImport("user32")] static extern int GetSystemMetrics(int which);
    [DllImport("user32")] static extern bool SetProcessDpiAwarenessContext(IntPtr context);
    [DllImport("user32", CharSet = CharSet.Unicode)] static extern bool EnumDisplaySettingsW(string device, int which, ref Mode mode);
    [DllImport("user32", CharSet = CharSet.Unicode)] static extern int ChangeDisplaySettingsW(ref Mode mode, uint flags);
    [DllImport("user32", CharSet = CharSet.Unicode)]
    static extern IntPtr SendMessageTimeoutW(IntPtr window, uint message, IntPtr w, string l, uint flags, uint time, out IntPtr answer);
    [DllImport("dwmapi")] static extern int DwmGetWindowAttribute(IntPtr window, uint which, out Rect at, int size);
    [DllImport("dwmapi", EntryPoint = "DwmGetWindowAttribute")]
    static extern int DwmGetWindowNumber(IntPtr window, uint which, out int number, int size);

    [DllImport("kernel32", CharSet = CharSet.Unicode, SetLastError = true)] static extern IntPtr CreateJobObjectW(IntPtr rights, string name);
    [DllImport("kernel32", SetLastError = true)] static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);
    [DllImport("kernel32", SetLastError = true)] static extern bool IsProcessInJob(IntPtr process, IntPtr job, out bool isIn);
    [DllImport("kernel32")] static extern IntPtr GetCurrentProcess();

    static readonly Dictionary<string, ushort> Named = new Dictionary<string, ushort>
    {
        ["enter"] = 0x0D, ["escape"] = 0x1B, ["tab"] = 0x09, ["space"] = 0x20, ["backspace"] = 0x08,
        ["delete"] = 0x2E, ["insert"] = 0x2D, ["home"] = 0x24, ["end"] = 0x23, ["pageup"] = 0x21,
        ["pagedown"] = 0x22, ["left"] = 0x25, ["up"] = 0x26, ["right"] = 0x27, ["down"] = 0x28,
        ["menu"] = 0x5D, ["printscreen"] = 0x2C,
    };
    static readonly Dictionary<string, ushort> Held = new Dictionary<string, ushort>
    {
        ["ctrl"] = 0x11, ["alt"] = 0x12, ["shift"] = 0x10, ["win"] = 0x5B,
    };

    /// Every window on the screen now that isn't in another one, from the front to the back.
    public static List<Shown> Windows()
    {
        var found = new List<Shown>();
        EnumWindows((window, data) =>
        {
            // One that Windows keeps ready but doesn't show is "cloaked" (14).
            int cloaked;
            if (!IsWindowVisible(window) || (DwmGetWindowNumber(window, 14, out cloaked, 4) == 0 && cloaked != 0)) return true;
            var title = new StringBuilder(256);
            var kind = new StringBuilder(256);
            int process;
            GetWindowTextW(window, title, title.Capacity);
            GetClassNameW(window, kind, kind.Capacity);
            GetWindowThreadProcessId(window, out process);
            found.Add(new Shown { Handle = window, Process = process, Title = title.ToString(), Class = kind.ToString() });
            return true;
        }, IntPtr.Zero);
        return found;
    }

    static readonly object Looks = new object();
    static HashSet<IntPtr> known;
    static List<string> came;
    static int looked;
    static long longest;

    /// From now on notes every window that comes, however short it's there.
    public static void Watch()
    {
        lock (Looks)
        {
            var first = known == null;
            known = new HashSet<IntPtr>();
            foreach (var one in Windows()) known.Add(one.Handle);
            came = new List<string>();
            looked = 0;
            longest = 0;
            if (first) new Thread(KeepLooking) { IsBackground = true, Priority = ThreadPriority.Highest }.Start();
        }
    }

    static void KeepLooking()
    {
        var clock = Stopwatch.StartNew();
        while (true)
        {
            Thread.Sleep(10);
            lock (Looks)
            {
                foreach (var one in Windows())
                {
                    if (!known.Add(one.Handle)) continue;
                    var program = "gone already";
                    try { program = Process.GetProcessById(one.Process).ProcessName; } catch (Exception) { }
                    came.Add(DateTime.Now.ToString("HH:mm:ss.fff") + " " + one.Class + " of " + one.Process + " (" + program + "), '" + one.Title + "'");
                }
                looked++;
                longest = Math.Max(longest, clock.ElapsedMilliseconds);
                clock.Restart();
            }
        }
    }

    /// The windows that came since [Watch].
    public static string[] Came() { lock (Looks) return came.ToArray(); }

    /// How well it was watched since then.
    public static string Watched() { lock (Looks) return "looked " + looked + " times, at most " + longest + " ms apart"; }

    static IntPtr job;

    /// Puts this process in a job object, as some editors and terminals do with what they start.
    /// All that's started from now on is in it.
    public static void IntoJob()
    {
        job = CreateJobObjectW(IntPtr.Zero, null);
        if (job == IntPtr.Zero || !AssignProcessToJobObject(job, GetCurrentProcess())) throw new Win32Exception();
    }

    /// Whether the process is in a job object at all, and in ours.
    public static string Jobs(Process process)
    {
        bool any, ours = false;
        if (!IsProcessInJob(process.Handle, IntPtr.Zero, out any)) throw new Win32Exception();
        if (job != IntPtr.Zero && !IsProcessInJob(process.Handle, job, out ours)) throw new Win32Exception();
        return ours ? "in the look's job object" : any ? "in a job object of the machine's" : "in no job object";
    }

    /// Without it Windows would tell us sizes as they'd be at 100 %.
    public static void SeeRealPixels() { SetProcessDpiAwarenessContext(new IntPtr(-4)); }

    /// Makes the display this large if it can be, and says how large it is.
    public static string ScreenSize(uint width, uint height)
    {
        var mode = new Mode { Size = (ushort)Marshal.SizeOf(typeof(Mode)) };
        var said = "";
        if (EnumDisplaySettingsW(null, -1, ref mode))
        {
            mode.Width = width;
            mode.Height = height;
            mode.Fields = 0x80000 | 0x100000; // its width and height
            var done = ChangeDisplaySettingsW(ref mode, 0);
            if (done != 0) said = " (it doesn't change: " + done + ")";
        }
        return GetSystemMetrics(0) + "x" + GetSystemMetrics(1) + said;
    }

    public static Rectangle Screen() { return new Rectangle(0, 0, GetSystemMetrics(0), GetSystemMetrics(1)); }

    /// The window as it's seen, title bar and all, without the shadow round it.
    public static Rectangle Outside(IntPtr window)
    {
        Rect at;
        if (IsIconic(window)) throw new InvalidOperationException("the window is minimized");
        if (DwmGetWindowAttribute(window, 9, out at, 16) != 0) GetWindowRect(window, out at);
        return Rectangle.Intersect(Rectangle.FromLTRB(at.Left, at.Top, at.Right, at.Bottom), Screen());
    }

    /// What's inside its title bar and borders.
    public static Rectangle Inside(IntPtr window)
    {
        Rect at;
        var corner = new Spot();
        GetClientRect(window, out at);
        ClientToScreen(window, ref corner);
        return new Rectangle(corner.X, corner.Y, at.Right, at.Bottom);
    }

    /// The middle of a button in the title bar: 0 to minimize, 1 to maximize or go back, 2 to
    /// close. Windows draws them and gives them no name; it says where all three are (5).
    public static Point InTitleBar(IntPtr window, int which)
    {
        Rect all, at;
        if (DwmGetWindowAttribute(window, 5, out all, 16) != 0 || all.Right <= all.Left)
            throw new InvalidOperationException("the window has no buttons in its title bar");
        GetWindowRect(window, out at);
        return new Point(at.Left + all.Left + (all.Right - all.Left) * (2 * which + 1) / 6, at.Top + (all.Top + all.Bottom) / 2);
    }

    /// Makes the inside this large, and the window whole on the screen.
    public static void Resize(IntPtr window, int width, int height)
    {
        Rect at;
        ShowWindow(window, 9);
        GetWindowRect(window, out at);
        var inside = Inside(window);
        SetWindowPos(window, IntPtr.Zero, 40, 40, width + at.Right - at.Left - inside.Width,
            height + at.Bottom - at.Top - inside.Height, 0x14);
    }

    /// Whether the window has the keys now. Windows lets only the program that had the last
    /// input change that, so a key without a meaning goes first.
    public static bool Front(IntPtr window)
    {
        for (var tried = 0; tried < 10; tried++)
        {
            if (GetForegroundWindow() == window) return true;
            Strike(0xE8, true);
            Strike(0xE8, false);
            if (IsIconic(window)) ShowWindow(window, 9);
            SetForegroundWindow(window);
            Thread.Sleep(100);
        }
        return GetForegroundWindow() == window;
    }

    /// The window that a click there would go to.
    public static IntPtr At(int x, int y) { return GetAncestor(WindowFromPoint(new Spot { X = x, Y = y }), 2); }

    public static void Close(IntPtr window) { PostMessageW(window, 0x10, IntPtr.Zero, IntPtr.Zero); }

    /// The process whose window has the keys now, a menu's too.
    public static int WhoHasKeys()
    {
        int process;
        GetWindowThreadProcessId(GetForegroundWindow(), out process);
        return process;
    }

    public static void Move(int x, int y)
    {
        // By way of a point beside it: an app sees a mouse that comes, not one that is there.
        SetCursorPos(x - 3, y - 3);
        Thread.Sleep(30);
        SetCursorPos(x, y);
        Send(new Input { It = new Either { Mouse = new MouseInput { Flags = 1 } } });
        Thread.Sleep(80);
    }

    public static void Button(string which, bool down)
    {
        uint flags = which == "right" ? (down ? 8u : 16u) : (down ? 2u : 4u);
        Send(new Input { It = new Either { Mouse = new MouseInput { Flags = flags } } });
        Thread.Sleep(30);
    }

    public static void Click(int x, int y, string which, int times)
    {
        Move(x, y);
        for (var i = 0; i < times; i++) { Button(which, true); Button(which, false); }
    }

    /// Down for a positive number, in the wheel's own steps of 120.
    public static void Wheel(int by)
    {
        Send(new Input { It = new Either { Mouse = new MouseInput { Flags = 0x800, Data = -by } } });
    }

    /// Keys as GPUI writes them: `ctrl-k`, `alt-left`, `f2`.
    public static void Keys(string written)
    {
        var parts = written.Split('-');
        var last = parts[parts.Length - 1];
        if (last == "" && written.EndsWith("-")) last = "-";
        var held = new List<ushort>();
        for (var i = 0; i < parts.Length - 1; i++)
        {
            ushort one;
            if (parts[i] == "") continue;
            if (!Held.TryGetValue(parts[i], out one)) throw new ArgumentException("no key to hold is called '" + parts[i] + "'");
            held.Add(one);
        }
        ushort key;
        int number;
        if (Named.TryGetValue(last, out key) || Held.TryGetValue(last, out key)) { }
        else if (last.Length > 1 && last[0] == 'f' && int.TryParse(last.Substring(1), out number) && number <= 24) key = (ushort)(0x6F + number);
        else if (last.Length == 1 && VkKeyScanW(last[0]) != -1) key = (ushort)(VkKeyScanW(last[0]) & 0xFF);
        else throw new ArgumentException("no key is called '" + last + "'");
        foreach (var one in held) Strike(one, true);
        Strike(key, true);
        Strike(key, false);
        held.Reverse();
        foreach (var one in held) Strike(one, false);
    }

    /// Letters as they are, whatever keyboard Windows has.
    public static void Type(string text)
    {
        foreach (var letter in text)
        {
            Send(new Input { Type = 1, It = new Either { Key = new KeyInput { Scan = letter, Flags = 4 } } });
            Send(new Input { Type = 1, It = new Either { Key = new KeyInput { Scan = letter, Flags = 6 } } });
            Thread.Sleep(10);
        }
    }

    /// Tells every window that Windows' colors are others now.
    public static void ColorsChanged()
    {
        IntPtr answer;
        SendMessageTimeoutW(new IntPtr(0xFFFF), 0x1A, IntPtr.Zero, "ImmersiveColorSet", 2, 2000, out answer);
    }

    static void Strike(ushort key, bool down)
    {
        // Those that a keyboard has twice, and Windows' own.
        var twice = (key >= 0x21 && key <= 0x2E) || key == 0x5B || key == 0x5D;
        uint flags = (down ? 0u : 2u) | (twice ? 1u : 0u);
        Send(new Input { Type = 1, It = new Either { Key = new KeyInput { Key = key, Scan = (ushort)MapVirtualKeyW(key, 0), Flags = flags } } });
        Thread.Sleep(15);
    }

    static void Send(Input input)
    {
        if (SendInput(1, new[] { input }, Marshal.SizeOf(typeof(Input))) != 1) throw new Win32Exception();
    }
}
