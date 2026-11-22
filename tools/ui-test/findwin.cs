// Trouve la fenêtre principale d'un processus : la plus grande fenêtre visible qui lui
// appartient (MainWindowHandle se trompe quand un menu ou une fenêtre d'IME est ouvert).
using System; using System.Runtime.InteropServices; using System.Diagnostics; using System.Text;
public class FW {
  delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  public struct RECT { public int L, T, R, B; }
  public static IntPtr L(int x, int y) { return (IntPtr)((y << 16) | (x & 0xFFFF)); }
  static System.Collections.Generic.HashSet<uint> Ids(string name) {
    var ids = new System.Collections.Generic.HashSet<uint>();
    foreach (var p in Process.GetProcessesByName(name)) ids.Add((uint)p.Id);
    return ids;
  }
  public static IntPtr Find(string name) {
    var ids = Ids(name);
    IntPtr best = IntPtr.Zero; long area = 0;
    EnumWindows((h, l) => { uint pid; GetWindowThreadProcessId(h, out pid);
      if (ids.Contains(pid) && IsWindowVisible(h)) { RECT r; GetClientRect(h, out r); long a = (long)(r.R - r.L) * (r.B - r.T); if (a > area) { area = a; best = h; } }
      return true; }, IntPtr.Zero);
    return best;
  }
  public static void List(string name) {
    var ids = Ids(name);
    EnumWindows((h, l) => { uint pid; GetWindowThreadProcessId(h, out pid);
      if (ids.Contains(pid)) { RECT r; GetWindowRect(h, out r); var sb = new StringBuilder(100); GetWindowText(h, sb, 100);
        Console.WriteLine(h + " visible=" + IsWindowVisible(h) + " " + r.L + "," + r.T + " " + (r.R - r.L) + "x" + (r.B - r.T) + " '" + sb + "'"); }
      return true; }, IntPtr.Zero);
  }
}
