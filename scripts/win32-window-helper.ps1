# Tiny Win32 window helper for desktop smoke scripts (PowerShell 5.1+).
# Modes: mainhwnd <pid> | edits <pid> | settext <hwnd> <text> | gettext <hwnd> | postclose <hwnd>
#        dump <pid> | capture <hwnd> <path> | clientsize <hwnd> | setsize <hwnd> <logicalW> <logicalH>
#        foreground <hwnd> | click <screenX> <screenY> | chordk | clientorigin <hwnd>
param(
    [Parameter(Mandatory = $true)][string]$Mode,
    [long]$Arg1 = 0,
    [string]$Text = "",
    [long]$Arg2 = 0
)

if ($Mode -eq "suspendafter") {
    # Sleep first, compile second: callers time this against another
    # process's request, so startup latency must not eat the delay budget.
    Start-Sleep -Milliseconds ([int]$Arg2)
    Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices;
public static class NtSusp {
    [DllImport("ntdll.dll")] public static extern int NtSuspendProcess(IntPtr h);
    [DllImport("kernel32.dll")] public static extern IntPtr OpenProcess(uint a, bool i, uint p);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
    public static void Susp(uint pid) { IntPtr h = OpenProcess(0x0800, false, pid); if (h != IntPtr.Zero) { NtSuspendProcess(h); CloseHandle(h); } }
}
"@
    [NtSusp]::Susp([uint32]$Arg1)
    exit 0
}

Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class Win32Smoke {
    // This helper must observe physical pixels: without per-monitor awareness
    // Windows virtualizes every coordinate by the display scale and screen
    // captures land offset from the target window.
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr context);
    public static void MakeDpiAware() { SetProcessDpiAwarenessContext((IntPtr)(-4)); }

    public delegate bool EnumProc(IntPtr hWnd, IntPtr lParam);

    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
    [DllImport("user32.dll")] public static extern bool EnumChildWindows(IntPtr h, EnumProc cb, IntPtr l);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr h, uint msg, IntPtr w, string l);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr h, uint msg, IntPtr w, StringBuilder l);

    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr h);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, IntPtr extra);
    [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, IntPtr extra);
    public const uint SWP_NOMOVE = 0x0002, SWP_NOZORDER = 0x0004;
    public const uint MOUSEEVENTF_LEFTDOWN = 0x0002, MOUSEEVENTF_LEFTUP = 0x0004;
    public const uint KEYEVENTF_KEYUP = 0x0002;

    public static int ClientWidth(IntPtr h) { RECT r; GetClientRect(h, out r); return r.Right - r.Left; }
    public static int ClientHeight(IntPtr h) { RECT r; GetClientRect(h, out r); return r.Bottom - r.Top; }
    public static string WindowRectOf(IntPtr h) {
        RECT r; GetWindowRect(h, out r);
        return r.Left + "," + r.Top + " " + (r.Right - r.Left) + "x" + (r.Bottom - r.Top);
    }
    public static string ClientOrigin(IntPtr h) {
        var p = new POINT { X = 0, Y = 0 };
        ClientToScreen(h, ref p);
        return p.X + " " + p.Y;
    }
    [DllImport("user32.dll")] public static extern IntPtr MonitorFromWindow(IntPtr h, uint flags);
    [StructLayout(LayoutKind.Sequential)] public struct MONITORINFO {
        public uint cbSize; public RECT rcMonitor, rcWork; public uint dwFlags;
    }
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern bool GetMonitorInfo(IntPtr h, ref MONITORINFO mi);

    public static string SetLogicalSize(IntPtr h, int logicalW, int logicalH) {
        uint dpi = GetDpiForWindow(h);
        if (dpi == 0) dpi = 96;
        int physW = (int)Math.Round(logicalW * dpi / 96.0);
        int physH = (int)Math.Round(logicalH * dpi / 96.0);
        RECT win; GetWindowRect(h, out win);
        int diffW = (win.Right - win.Left) - ClientWidth(h);
        int diffH = (win.Bottom - win.Top) - ClientHeight(h);
        int totalW = physW + diffW, totalH = physH + diffH;
        int left = win.Left, top = win.Top;
        var mi = new MONITORINFO { cbSize = (uint)Marshal.SizeOf(typeof(MONITORINFO)) };
        if (GetMonitorInfo(MonitorFromWindow(h, 2), ref mi)) {
            if (left + totalW > mi.rcWork.Right) left = Math.Max(mi.rcWork.Left, mi.rcWork.Right - totalW);
            if (left < mi.rcWork.Left) left = mi.rcWork.Left;
            if (top + totalH > mi.rcWork.Bottom) top = Math.Max(mi.rcWork.Top, mi.rcWork.Bottom - totalH);
            if (top < mi.rcWork.Top) top = mi.rcWork.Top;
        }
        SetWindowPos(h, IntPtr.Zero, left, top, totalW, totalH, SWP_NOZORDER);
        return ClientWidth(h) + "x" + ClientHeight(h) + "@" + dpi;
    }
    public static void CaptureClient(IntPtr h, string path) {
        var p = new POINT { X = 0, Y = 0 };
        ClientToScreen(h, ref p);
        int w = ClientWidth(h), ht = ClientHeight(h);
        using (var bmp = new System.Drawing.Bitmap(w, ht)) {
            using (var g = System.Drawing.Graphics.FromImage(bmp)) {
                g.CopyFromScreen(p.X, p.Y, 0, 0, new System.Drawing.Size(w, ht));
            }
            bmp.Save(path, System.Drawing.Imaging.ImageFormat.Png);
        }
    }
    public static void WheelAt(int x, int y, int notches) {
        SetCursorPos(x, y);
        mouse_event(0x0800, 0, 0, (uint)(notches * 120), IntPtr.Zero);
    }
    public static void DragAt(int x1, int y1, int x2, int y2) {
        SetCursorPos(x1, y1);
        mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, IntPtr.Zero);
        for (int i = 1; i <= 12; i++) {
            SetCursorPos(x1 + (x2 - x1) * i / 12, y1 + (y2 - y1) * i / 12);
            System.Threading.Thread.Sleep(30);
        }
        mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, IntPtr.Zero);
    }
    public static void ClickAt(int x, int y) {
        SetCursorPos(x, y);
        mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, IntPtr.Zero);
        System.Threading.Thread.Sleep(60);
        mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, IntPtr.Zero);
    }
    [DllImport("ntdll.dll")] public static extern int NtSuspendProcess(IntPtr h);
    [DllImport("ntdll.dll")] public static extern int NtResumeProcess(IntPtr h);
    [DllImport("kernel32.dll")] public static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
    public static void SuspendPid(uint pid) {
        IntPtr h = OpenProcess(0x0800, false, pid); // PROCESS_SUSPEND_RESUME
        if (h != IntPtr.Zero) { NtSuspendProcess(h); CloseHandle(h); }
    }
    public static void ResumePid(uint pid) {
        IntPtr h = OpenProcess(0x0800, false, pid);
        if (h != IntPtr.Zero) { NtResumeProcess(h); CloseHandle(h); }
    }
    public static void PostKey(IntPtr h, uint vk) {
        PostMessage(h, 0x0100, (IntPtr)vk, (IntPtr)1); // WM_KEYDOWN
    }
    public static void Key(byte vk) {
        keybd_event(vk, 0, 0, IntPtr.Zero);
        keybd_event(vk, 0, KEYEVENTF_KEYUP, IntPtr.Zero);
    }
    public static void ChordCtrlV() {
        keybd_event(0x11, 0, 0, IntPtr.Zero);
        keybd_event(0x56, 0, 0, IntPtr.Zero);
        keybd_event(0x56, 0, KEYEVENTF_KEYUP, IntPtr.Zero);
        keybd_event(0x11, 0, KEYEVENTF_KEYUP, IntPtr.Zero);
    }
    public static void ChordCtrlK() {
        keybd_event(0x11, 0, 0, IntPtr.Zero); // VK_CONTROL
        keybd_event(0x4B, 0, 0, IntPtr.Zero); // K
        keybd_event(0x4B, 0, KEYEVENTF_KEYUP, IntPtr.Zero);
        keybd_event(0x11, 0, KEYEVENTF_KEYUP, IntPtr.Zero);
    }

    public static long Area(IntPtr h) {
        RECT r; if (!GetWindowRect(h, out r)) return 0;
        return (long)(r.Right - r.Left) * (r.Bottom - r.Top);
    }
    public static string ClassOf(IntPtr h) {
        var sb = new StringBuilder(256);
        GetClassName(h, sb, sb.Capacity);
        return sb.ToString();
    }
    public static string Describe(IntPtr h) {
        var sb = new StringBuilder(256);
        GetWindowText(h, sb, sb.Capacity);
        return h.ToInt64() + " class=" + ClassOf(h) + " visible=" + IsWindowVisible(h)
            + " area=" + Area(h) + " text=" + sb;
    }
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder sb, int max);

    public static List<string> DumpForPid(uint targetPid) {
        var lines = new List<string>();
        var tops = new List<IntPtr>();
        EnumWindows((h, l) => {
            uint pid; GetWindowThreadProcessId(h, out pid);
            if (pid == targetPid) { tops.Add(h); lines.Add("TOP " + Describe(h)); }
            return true;
        }, IntPtr.Zero);
        foreach (var top in tops) {
            EnumChildWindows(top, (h, l) => { lines.Add("CHILD " + Describe(h)); return true; }, IntPtr.Zero);
        }
        return lines;
    }

    public static List<string> VisibleEditsForPid(uint targetPid) {
        var found = new List<string>();
        var tops = new List<IntPtr>();
        EnumWindows((h, l) => {
            uint pid; GetWindowThreadProcessId(h, out pid);
            if (pid == targetPid) {
                tops.Add(h);
                if (IsWindowVisible(h) && string.Equals(ClassOf(h), "EDIT", StringComparison.OrdinalIgnoreCase))
                    found.Add(h.ToInt64() + " " + Area(h));
            }
            return true;
        }, IntPtr.Zero);
        // The GPUI composer is a WS_CHILD EDIT hosted by the GPUI window.
        foreach (var top in tops) {
            EnumChildWindows(top, (h, l) => {
                if (IsWindowVisible(h) && string.Equals(ClassOf(h), "EDIT", StringComparison.OrdinalIgnoreCase))
                    found.Add(h.ToInt64() + " " + Area(h));
                return true;
            }, IntPtr.Zero);
        }
        return found;
    }
}
"@ -ReferencedAssemblies @("System.Drawing")
[Win32Smoke]::MakeDpiAware()

switch ($Mode) {
    "mainhwnd" {
        $p = Get-Process -Id $Arg1 -ErrorAction Stop
        $p.Refresh()
        Write-Output $p.MainWindowHandle.ToInt64()
    }
    "edits" {
        [Win32Smoke]::VisibleEditsForPid([uint32]$Arg1)
    }
    "dump" {
        [Win32Smoke]::DumpForPid([uint32]$Arg1)
    }
    "settext" {
        [void][Win32Smoke]::SendMessage([IntPtr]$Arg1, 0x000C, [IntPtr]::Zero, $Text)
    }
    "gettext" {
        $sb = New-Object Text.StringBuilder 8192
        [void][Win32Smoke]::SendMessage([IntPtr]$Arg1, 0x000D, [IntPtr]8192, $sb)
        Write-Output $sb.ToString()
    }
    "postclose" {
        [void][Win32Smoke]::PostMessage([IntPtr]$Arg1, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)
    }
    "capture" {
        [Win32Smoke]::CaptureClient([IntPtr]$Arg1, $Text)
    }
    "winrect" {
        Write-Output ([Win32Smoke]::WindowRectOf([IntPtr]$Arg1))
    }
    "clientsize" {
        Write-Output "$([Win32Smoke]::ClientWidth([IntPtr]$Arg1)) $([Win32Smoke]::ClientHeight([IntPtr]$Arg1))"
    }
    "clientorigin" {
        Write-Output ([Win32Smoke]::ClientOrigin([IntPtr]$Arg1))
    }
    "setsize" {
        $parts = $Text -split 'x'
        Write-Output ([Win32Smoke]::SetLogicalSize([IntPtr]$Arg1, [int]$parts[0], [int]$parts[1]))
    }
    "foreground" {
        [void][Win32Smoke]::BringWindowToTop([IntPtr]$Arg1)
        [void][Win32Smoke]::SetForegroundWindow([IntPtr]$Arg1)
    }
    "click" {
        [Win32Smoke]::ClickAt([int]$Arg1, [int]$Text)
    }
    "clientclick" {
        # clientclick <hwnd> <x> <y> (client pixels; Arg1=hwnd Text=x Arg2=y)
        $lp = [IntPtr]((([int64]$Arg2) -shl 16) -bor (([int]$Text) -band 0xFFFF))
        $wpDown = [IntPtr]1
        [void][Win32Smoke]::PostMessage([IntPtr]$Arg1, 0x0200, [IntPtr]::Zero, $lp)
        [void][Win32Smoke]::PostMessage([IntPtr]$Arg1, 0x0201, $wpDown, $lp)
        Start-Sleep -Milliseconds 70
        [void][Win32Smoke]::PostMessage([IntPtr]$Arg1, 0x0202, [IntPtr]::Zero, $lp)
    }
    "drag" {
        # drag <x1> <y1> <x2> <y2> via Arg1=x1 Text=y1 Arg2=x2 and env SMOKE_Y2
        [Win32Smoke]::DragAt([int]$Arg1, [int]$Text, [int]$Arg2, [int]$env:SMOKE_Y2)
    }
    "wheel" {
        $notches = if ($env:SMOKE_NOTCHES) { [int]$env:SMOKE_NOTCHES } else { [int]$Arg2 }
        [Win32Smoke]::WheelAt([int]$Arg1, [int]$Text, $notches)
    }
    "chordk" {
        [Win32Smoke]::ChordCtrlK()
    }
    "chordv" {
        [Win32Smoke]::ChordCtrlV()
    }
    "iconic" {
        Write-Output ([Win32Smoke]::IsIconic([IntPtr]$Arg1))
    }
    "restorewin" {
        [void][Win32Smoke]::ShowWindow([IntPtr]$Arg1, 9) # SW_RESTORE
    }
    "suspend" {
        [Win32Smoke]::SuspendPid([uint32]$Arg1)
    }
    "suspendafter" {
        Start-Sleep -Milliseconds ([int]$Arg2)
        [Win32Smoke]::SuspendPid([uint32]$Arg1)
    }
    "keythensuspend" {
        # keythensuspend <editHwnd> <backendPid> <delayMs>: post Enter to the
        # editor, sleep precisely, then suspend the backend mid-request.
        [Win32Smoke]::PostKey([IntPtr]$Arg1, 13)
        Start-Sleep -Milliseconds ([int]$Arg2)
        [Win32Smoke]::SuspendPid([uint32]$Text)
    }
    "resume" {
        [Win32Smoke]::ResumePid([uint32]$Arg1)
    }
    "postkey" {
        [Win32Smoke]::PostKey([IntPtr]$Arg1, [uint32]$Arg2)
    }
    "key" {
        [Win32Smoke]::Key([byte]$Arg1)
    }
    default { throw "unknown mode $Mode" }
}
