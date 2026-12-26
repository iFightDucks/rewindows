# Shared by the search tests. Load it with ". $PSScriptRoot\launcher.ps1".

# Runs inside. A launcher that asks like Vicinae, and a normal listing to compare with.
$launcher = {
    Add-Type -TypeDefinition @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
public static class Launcher {
    [StructLayout(LayoutKind.Sequential)] struct Data { public IntPtr Kind; public int Size; public IntPtr Bytes; }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct Class {
        public uint Style; public Proc Proc; public int A, B; public IntPtr Instance, Icon, Cursor, Background;
        public string Menu, Name; }
    [StructLayout(LayoutKind.Sequential)] struct Msg { public IntPtr W; public uint M; public IntPtr A, B; public uint T; public int X, Y; }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode, Pack = 4)] struct Found {
        public uint Attributes; public long Created, Accessed, Written; public uint SizeHigh, SizeLow, Tag, Reserved;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)] public string Name;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 14)] public string Short; }
    delegate IntPtr Proc(IntPtr w, uint m, IntPtr a, IntPtr b);
    [DllImport("user32", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowW(string c, string t);
    [DllImport("user32", CharSet = CharSet.Unicode)] static extern ushort RegisterClassW(ref Class c);
    [DllImport("user32", CharSet = CharSet.Unicode)] static extern IntPtr CreateWindowExW(uint e, string c, string t, uint s, int x, int y, int w, int h, IntPtr p, IntPtr m, IntPtr i, IntPtr l);
    [DllImport("user32")] static extern IntPtr DefWindowProcW(IntPtr w, uint m, IntPtr a, IntPtr b);
    [DllImport("user32")] static extern IntPtr SendMessageW(IntPtr w, uint m, IntPtr a, ref Data d);
    [DllImport("user32")] static extern bool PeekMessageW(out Msg m, IntPtr w, uint a, uint b, uint r);
    [DllImport("kernel32", CharSet = CharSet.Unicode, SetLastError = true)] static extern IntPtr FindFirstFileW(string p, out Found f);
    [DllImport("kernel32", CharSet = CharSet.Unicode)] static extern bool FindNextFileW(IntPtr h, out Found f);
    [DllImport("kernel32")] static extern bool FindClose(IntPtr h);

    static byte[] reply; static IntPtr own; static Proc keep = OnMessage;
    static IntPtr OnMessage(IntPtr w, uint m, IntPtr a, IntPtr b) {
        if (m != 0x4A) return DefWindowProcW(w, m, a, b);
        Data d = (Data)Marshal.PtrToStructure(b, typeof(Data));
        reply = new byte[d.Size]; Marshal.Copy(d.Bytes, reply, 0, d.Size);
        return (IntPtr)1;
    }
    public static bool IsThere() { return FindWindowW("EVERYTHING_TASKBAR_NOTIFICATION", null) != IntPtr.Zero; }
    public static double Milliseconds; public static int Total;
    public static string[] Ask(string text, uint most, uint sort) {
        if (own == IntPtr.Zero) {
            Class c = new Class { Proc = keep, Name = "asker" }; RegisterClassW(ref c);
            own = CreateWindowExW(0, "asker", "", 0, 0, 0, 0, 0, (IntPtr)(-3), IntPtr.Zero, IntPtr.Zero, IntPtr.Zero);
        }
        var q = new List<byte>();
        foreach (uint n in new uint[] { (uint)own, 7, 0, 0, most, 4, sort }) q.AddRange(BitConverter.GetBytes(n));
        q.AddRange(Encoding.Unicode.GetBytes(text + "\0"));
        GCHandle pin = GCHandle.Alloc(q.ToArray(), GCHandleType.Pinned);
        Data d = new Data { Kind = (IntPtr)18, Size = q.Count, Bytes = pin.AddrOfPinnedObject() };
        reply = null; var timer = System.Diagnostics.Stopwatch.StartNew();
        IntPtr ok = SendMessageW(FindWindowW("EVERYTHING_TASKBAR_NOTIFICATION", null), 0x4A, own, ref d);
        Msg m; while (ok != IntPtr.Zero && reply == null && timer.ElapsedMilliseconds < 30000) PeekMessageW(out m, IntPtr.Zero, 0, 0, 1);
        Milliseconds = timer.Elapsed.TotalMilliseconds; pin.Free();
        if (reply == null) throw new Exception("no answer");
        Total = BitConverter.ToInt32(reply, 0);
        var names = new string[BitConverter.ToInt32(reply, 4)];
        for (int i = 0; i < names.Length; i++) {
            int at = BitConverter.ToInt32(reply, 24 + i * 8);
            names[i] = Encoding.Unicode.GetString(reply, at + 4, BitConverter.ToInt32(reply, at) * 2);
        }
        return names;
    }
    // Everything Windows itself lists, without going into links to other folders.
    public static List<string> Closed = new List<string>();
    public static HashSet<string> List(string drive) {
        var all = new HashSet<string>(); var open = new Stack<string>(); open.Push(drive);
        while (open.Count > 0) {
            string folder = open.Pop(); Found f; IntPtr h = FindFirstFileW(@"\\?\" + folder + @"\*", out f);
            if (h == (IntPtr)(-1)) { Closed.Add(folder + @"\"); continue; }
            do {
                if (f.Name == "." || f.Name == "..") continue;
                string path = folder + @"\" + f.Name; all.Add(path);
                if ((f.Attributes & 0x410) == 0x10) open.Push(path);
            } while (FindNextFileW(h, out f));
            FindClose(h);
        }
        return all;
    }
    // The same folders as LEFT_OUT in crates/rw-search/src/index.rs
    static System.Text.RegularExpressions.Regex leftOut = new System.Text.RegularExpressions.Regex(
        @"\\(\$recycle\.bin|\.cache|\.git|\.gradle|\.next|\.rustup|\.venv|__pycache__|archive-v0|cache_data|cachestorage|code cache|node_modules|site-packages|venv|winsxs)\\",
        System.Text.RegularExpressions.RegexOptions.IgnoreCase);
    public static bool IsLeftOut(string path) { return leftOut.IsMatch(path); }
    static bool IsClosed(string path) { foreach (string c in Closed) if (path.StartsWith(c)) return true; return false; }
    public static List<string> Missing(HashSet<string> before, HashSet<string> after, string[] ours) {
        var known = new HashSet<string>(ours); var missing = new List<string>();
        foreach (string p in before) if (after.Contains(p) && !known.Contains(p) && !IsLeftOut(p)) missing.Add(p);
        return missing;
    }
    public static List<string> Extra(HashSet<string> before, HashSet<string> after, string[] ours) {
        var extra = new List<string>();
        foreach (string p in ours) if (!before.Contains(p) && !after.Contains(p) && !IsClosed(p)) extra.Add(p);
        return extra;
    }
}
'@
}
