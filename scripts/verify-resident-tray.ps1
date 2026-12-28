param(
    [Parameter(Mandatory)][int]$ServicePid,
    [switch]$Activate
)

# Only query the hidden service window created by this test. Explorer may
# put the icon in the overflow area, so do not click a taskbar coordinate.
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class ResidentTray {
    [StructLayout(LayoutKind.Sequential)]
    public struct Icon { public int size; public IntPtr hwnd; public uint id; public Guid guid; }
    [StructLayout(LayoutKind.Sequential)]
    public struct Rect { public int left, top, right, bottom; }
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string title);
    [DllImport("user32.dll")]
    static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("shell32.dll")]
    static extern int Shell_NotifyIconGetRect(ref Icon icon, out Rect rect);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    static extern bool PostMessage(IntPtr hwnd, uint message, IntPtr w, IntPtr l);
    public static string Check(uint expected, bool activate) {
        IntPtr h = IntPtr.Zero;
        while ((h = FindWindowEx(IntPtr.Zero, h, "ChaoBot.Resident", "ChaoBot")) != IntPtr.Zero) {
            uint pid;
            GetWindowThreadProcessId(h, out pid);
            if (pid != expected) continue;
            Icon icon = new Icon { hwnd = h, size = Marshal.SizeOf(typeof(Icon)), id = 1 };
            Rect rect;
            int status = Shell_NotifyIconGetRect(ref icon, out rect);
            // ID 2 is never registered. Check the same window as a negative control.
            icon.id = 2;
            Rect absent;
            int missing = Shell_NotifyIconGetRect(ref icon, out absent);
            // Exercise the application's left-button callback without moving the cursor.
            if (activate && !PostMessage(h, 0x8000 + 10, (IntPtr)1, (IntPtr)0x202))
                throw new Exception("Could not deliver tray callback");
            return String.Format("Tray icon query HRESULT 0x{0:X8}, rect {1},{2},{3},{4}, absent 0x{5:X8}",
                status, rect.left, rect.top, rect.right, rect.bottom, missing);
        }
        throw new Exception("Test process has no resident window");
    }
}
'@
[ResidentTray]::Check($ServicePid, $Activate.IsPresent)
