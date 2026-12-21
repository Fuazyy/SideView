# Run on an unlocked desktop after building the release binary.
# pwsh -NoProfile -File .\tests\smoke.ps1 [-Exe .\Sideview.exe] [-Screenshot]
param([string]$Exe = "$PSScriptRoot\..\target\release\sideview.exe", [switch]$Screenshot, [switch]$InternetHost)
$ErrorActionPreference = 'Stop'

$assemblies = 'System', 'System.Drawing', 'System.Windows.Forms'
if ($PSVersionTable.PSEdition -eq 'Core') {
    $assemblies += 'System.Drawing.Primitives', 'System.Drawing.Common', 'System.Windows.Forms.Primitives',
        'System.Diagnostics.Process', 'System.Threading.Thread', 'System.ComponentModel.Primitives',
        'System.Console', 'System.ComponentModel.TypeConverter', 'System.Threading'
    $assemblies += (Get-ChildItem "$PSHOME\System.Private.Windows.*.dll").FullName
}
Add-Type -ReferencedAssemblies $assemblies -TypeDefinition @'
using System;
using System.Diagnostics;
using System.Drawing;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Forms;

public static class SideviewSmoke {
    public static string Screenshot;
    public static bool InternetHost;
    const string Panel = "Sideview.Controls", Preview = "Sideview.Preview";
    const int WM_HOTKEY = 0x312, WM_SYSCOMMAND = 0x112;
    static readonly IntPtr Zero = IntPtr.Zero;
    [StructLayout(LayoutKind.Sequential)]
    struct Rect { public int Left, Top, Right, Bottom; }

    [DllImport("user32")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr dpi);
    [DllImport("user32", CharSet=CharSet.Unicode)] static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string title);
    [DllImport("user32")] static extern int GetWindowThreadProcessId(IntPtr h, out int pid);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32")] static extern bool GetWindowRect(IntPtr h, out Rect r);
    [DllImport("user32")] static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
    [DllImport("user32")] static extern IntPtr GetDlgItem(IntPtr h, int id);
    [DllImport("user32")] static extern IntPtr SendMessage(IntPtr h, int msg, IntPtr wp, IntPtr lp);
    [DllImport("user32", EntryPoint="SendMessageW", CharSet=CharSet.Unicode)]
    static extern IntPtr ReadLabel(IntPtr h, int msg, IntPtr cap, System.Text.StringBuilder label);
    static string Label(IntPtr button) {
        var text = new System.Text.StringBuilder(64);
        ReadLabel(button, 0x000d, (IntPtr)text.Capacity, text);
        return text.ToString();
    }
    [DllImport("user32")] static extern bool IsIconic(IntPtr h);
    [DllImport("user32")] static extern IntPtr WindowFromPoint(Point point);
    [DllImport("user32")] static extern bool PostMessage(IntPtr h, int msg, IntPtr wp, IntPtr lp);
    [DllImport("user32")] static extern IntPtr GetDC(IntPtr h);
    [DllImport("user32")] static extern int ReleaseDC(IntPtr h, IntPtr dc);
    [DllImport("gdi32")] static extern bool BitBlt(IntPtr dst, int x, int y, int w, int h,
        IntPtr src, int sx, int sy, int flags);

    static IntPtr OwnWindow(string cls, Process app) {
        IntPtr h = Zero;
        while ((h=FindWindowEx(Zero,h,cls,null)) != Zero) {
            int pid;
            GetWindowThreadProcessId(h, out pid);
            if (pid==app.Id) return h;
        }
        return Zero;
    }

    static Rectangle Bounds(Process app) {
        IntPtr h = OwnWindow(Preview, app);
        Rect r;
        return h != Zero && IsWindowVisible(h) && GetWindowRect(h, out r)
            ? Rectangle.FromLTRB(r.Left, r.Top, r.Right, r.Bottom) : Rectangle.Empty;
    }

    static void Send(Process app, int msg, int code) {
        IntPtr h = OwnWindow(Panel, app);
        int keys = msg == WM_HOTKEY ? ((0x76 + code) << 16) | 6 : 0;
        if (h == Zero || !PostMessage(h, msg, (IntPtr)code, (IntPtr)keys))
            throw new Exception("Could not post a test message to Sideview.");
    }

    static void Check(string label, Func<bool> condition, int timeout = 5000) {
        Stopwatch timer = Stopwatch.StartNew();
        do {
            Application.DoEvents();
            if (condition()) { Console.WriteLine("PASS  " + label); return; }
            Thread.Sleep(25);
        } while (timer.ElapsedMilliseconds < timeout);
        throw new Exception("Timed out checking " + label);
    }

    // Read only the center pixel of our visible preview. Include layered windows.
    static Color Pixel(Process app) {
        Rectangle r = Bounds(app);
        if (r.IsEmpty) throw new Exception("Test preview disappeared.");
        using (var bitmap = new Bitmap(1, 1)) {
            using (var g = Graphics.FromImage(bitmap)) {
                IntPtr dc = GetDC(Zero), target = g.GetHdc();
                try {
                    if (!BitBlt(target, 0, 0, 1, 1, dc, r.Left + r.Width / 2,
                                r.Top + r.Height / 2, 0x40CC0020))
                        throw new Exception("Unable to sample preview.");
                } finally { g.ReleaseHdc(target); ReleaseDC(Zero, dc); }
            }
            return bitmap.GetPixel(0, 0);
        }
    }

    public static void Run(string exe) {
        IntPtr oldDpi = SetThreadDpiAwarenessContext((IntPtr)(-4));
        if (oldDpi == Zero) throw new Exception("Could not enable per-monitor DPI awareness.");
        try {
            using (var source = new Form { Text = "Discord Popout - Test stream",
                StartPosition = FormStartPosition.CenterScreen,
                ClientSize = new Size(640, 360), BackColor = Color.Red })
            using (var backing = new Form { FormBorderStyle = FormBorderStyle.None,
                StartPosition = FormStartPosition.Manual, BackColor = Color.Black, ShowInTaskbar = false,
                Bounds = new Rectangle(0, 0, 1, 1), TopMost = true }) {
                source.Show();
                source.Refresh();
                backing.Show();
                using (var app = Process.Start(exe, "--source-hwnd " + source.Handle.ToInt64())) {
                    try { Test(app, source, backing); }
                    finally {
                        if (!app.HasExited) {
                            app.CloseMainWindow();
                            if (!app.WaitForExit(2000)) app.Kill();
                        }
                    }
                }
            }
        } finally { SetThreadDpiAwarenessContext(oldDpi); }
    }

    static void Test(Process app, Form source, Form backing) {
        Check("visible overlay", () => !Bounds(app).IsEmpty);
        Rectangle first = Bounds(app);
        backing.Bounds = first;
        backing.Refresh();
        var point = new Point(first.Left + first.Width / 2, first.Top + first.Height / 2);
        Thread.Sleep(450);
        Application.DoEvents();
        Check("clicks reach backing window", () => WindowFromPoint(point) == backing.Handle);
        Check("red frame over backing window", () => Pixel(app).R > 225);
        source.BackColor = Color.Lime;
        source.Refresh();
        Check("updated green frame", () => { Color c = Pixel(app); return c.G > 225 && c.R < 30; });

        // Exercise the real slider with key messages addressed only to the test app.
        IntPtr controls = OwnWindow(Panel, app);
        IntPtr slider = GetDlgItem(controls, 40);
        if (slider == Zero) throw new Exception("Missing transparency slider");
        Action<Keys> key = k => {
            SendMessage(slider, 0x100, (IntPtr)k, (IntPtr)1);
            SendMessage(slider, 0x101, (IntPtr)k, (IntPtr)1);
        };
        for (int i = 0; i < 4; i++) key(Keys.PageDown);
        for (int i = 0; i < 5; i++) key(Keys.Right);
        Check("45% transparency", () => {
            int g = Pixel(app).G;
            return SendMessage(slider, 0x400, Zero, Zero).ToInt32() == 45 && g > 100 && g < 215;
        });
        if (Screenshot != null) {
            IntPtr panel = OwnWindow(Panel, app);
            Rect r;
            if (panel != Zero && GetWindowRect(panel, out r)) {
                using (var bitmap = new Bitmap(r.Right-r.Left, r.Bottom-r.Top)) {
                    using (var g = Graphics.FromImage(bitmap)) {
                        IntPtr dc = g.GetHdc();
                        try { PrintWindow(panel, dc, 2); } finally { g.ReleaseHdc(dc); }
                    }
                    bitmap.Save(Screenshot, System.Drawing.Imaging.ImageFormat.Png);
                }
            }
        }
        key(Keys.End);
        Check("100% transparent", () => Pixel(app).G < 25);
        key(Keys.Home);
        Check("0% transparent", () => Pixel(app).G > 225);
        backing.Hide();
        IntPtr toggle = GetDlgItem(controls, 50);
        SendMessage(toggle, 0xf5, Zero, Zero);
        Check("hide button", () => Bounds(app).IsEmpty);
        SendMessage(toggle, 0xf5, Zero, Zero);
        Check("show button", () => Bounds(app) == first);
        Send(app, WM_SYSCOMMAND, 0xf020);
        Check("preview remains visible with controls minimized", () =>
            IsIconic(controls) && Bounds(app) == first && Pixel(app).G > 225);
        Send(app, WM_HOTKEY, 1);
        Check("hide", () => Bounds(app).IsEmpty);
        Send(app, WM_HOTKEY, 1);
        Check("show", () => Bounds(app) == first);
        Send(app, WM_HOTKEY, 2);
        Check("change corner", () => !Bounds(app).IsEmpty && Bounds(app).Location != first.Location);
        Send(app, WM_HOTKEY, 3);
        Check("resize", () => !Bounds(app).IsEmpty && Bounds(app).Width != first.Width);
        source.ClientSize = new Size(480,360);
        Check("adapt to 4:3 source", () => {
            var r = Bounds(app);
            return !r.IsEmpty && Math.Abs(r.Width * 3 - r.Height * 4) <= 2;
        });
        source.WindowState = FormWindowState.Minimized;
        Check("hide minimized source", () => Bounds(app).IsEmpty);
        source.WindowState = FormWindowState.Normal;
        Check("restore source", () => !Bounds(app).IsEmpty && Pixel(app).G > 225);

        TimeSpan cpu = app.TotalProcessorTime;
        Stopwatch clock = Stopwatch.StartNew();
        int frames = 0;
        while (clock.ElapsedMilliseconds < 4000) {
            source.BackColor = Color.FromArgb(0, 225 + (++frames % 30), 0);
            source.Refresh();
            Application.DoEvents();
            Thread.Sleep(30);
        }
        app.Refresh();
        Console.WriteLine("Sideview only: {0:F2} MiB working set, {1:F2} MiB private," +
            " {2:F1} ms CPU over {3:F2} s with {4} source repaints",
            app.WorkingSet64 / 1048576.0, app.PrivateMemorySize64 / 1048576.0,
            (app.TotalProcessorTime - cpu).TotalMilliseconds, clock.Elapsed.TotalSeconds, frames);
        source.Close();
        Check("hide closed source", () => Bounds(app).IsEmpty && !app.HasExited);
        if (InternetHost) {
            // Do not read, copy, or log the invitation. Only inspect labels.
            SendMessage(GetDlgItem(controls, 55), 0xf5, Zero, Zero);
            IntPtr host = GetDlgItem(controls, 102), join = GetDlgItem(controls, 103);
            Check("internet invite control", () => Label(host) == "Internet invite");
            SendMessage(host, 0xf5, Zero, Zero);
            Check("internet invitation ready", () => Label(host) == "Copy invite" && Label(join) == "Disconnect", 35000);
            SendMessage(join, 0xf5, Zero, Zero);
            Check("host disconnected", () => Label(host) == "Internet invite");
        }
    }
}
'@
[SideviewSmoke]::InternetHost = $InternetHost.IsPresent
if ($Screenshot) {
    [SideviewSmoke]::Screenshot = Join-Path $PSScriptRoot '..\target\panel.png'
}
# Give the synthetic instance private preferences and temporary shortcuts.
$profileDir = Join-Path $PSScriptRoot ("..\target\smoke-" + [guid]::NewGuid().ToString("N"))
$settingsDir = Join-Path $profileDir 'Sideview'
$null = New-Item -ItemType Directory -Path $settingsDir
Set-Content -LiteralPath (Join-Path $settingsDir 'keybinds.txt') -Value '7:124,7:125,7:126,7:127,-,-,-,-' -Encoding ascii
$previousData = $env:LOCALAPPDATA
try {
    $env:LOCALAPPDATA = (Resolve-Path -LiteralPath $profileDir).Path
    [SideviewSmoke]::Run((Resolve-Path -LiteralPath $Exe).Path)
} finally {
    $env:LOCALAPPDATA = $previousData
}
