# Sets which systemd-boot entry starts next, once, from Windows: the EFI variable LoaderEntryOneShot.
# Needs an administrator. Restarts nothing.   back-to-linux.ps1 <entry.conf>
param([Parameter(Mandatory)][string]$Entry)
$ErrorActionPreference = "Stop"
Add-Type @'
using System; using System.ComponentModel; using System.Runtime.InteropServices;
public static class Efi {
  [StructLayout(LayoutKind.Sequential, Pack = 1)] struct Priv { public int Count; public long Luid; public int Attr; }
  [DllImport("kernel32.dll")] static extern IntPtr GetCurrentProcess();
  [DllImport("advapi32.dll", SetLastError = true)] static extern bool OpenProcessToken(IntPtr p, int access, out IntPtr t);
  [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool LookupPrivilegeValue(string s, string n, out long l);
  [DllImport("advapi32.dll", SetLastError = true)] static extern bool AdjustTokenPrivileges(IntPtr t, bool off, ref Priv p, int n, IntPtr a, IntPtr b);
  [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool SetFirmwareEnvironmentVariableEx(string n, string g, byte[] v, int size, int attr);
  [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern int GetFirmwareEnvironmentVariable(string n, string g, byte[] v, int size);
  public static void Allow() {
    IntPtr t; Priv p; p.Count = 1; p.Attr = 2;
    if (!OpenProcessToken(GetCurrentProcess(), 0x28, out t)) throw new Win32Exception();
    if (!LookupPrivilegeValue(null, "SeSystemEnvironmentPrivilege", out p.Luid)) throw new Win32Exception();
    AdjustTokenPrivileges(t, false, ref p, 0, IntPtr.Zero, IntPtr.Zero);
    if (Marshal.GetLastWin32Error() != 0) throw new Win32Exception();
  }
  public static void Set(string n, string g, byte[] v) { if (!SetFirmwareEnvironmentVariableEx(n, g, v, v.Length, 7)) throw new Win32Exception(); }
  public static byte[] Get(string n, string g) {
    var b = new byte[4096]; int k = GetFirmwareEnvironmentVariable(n, g, b, b.Length); if (k == 0) throw new Win32Exception(); Array.Resize(ref b, k); return b;
  }
}
'@
$guid = "{4a67b082-0a4c-41cf-b6c7-440b29bb8c4f}"
[Efi]::Allow()
$known = [Text.Encoding]::Unicode.GetString([Efi]::Get("LoaderEntries", $guid)).Split([char]0) | Where-Object { $_ }
if ($known -notcontains $Entry) { throw "the boot loader lists no $Entry, only: $($known -join ', ')" }
[Efi]::Set("LoaderEntryOneShot", $guid, [Text.Encoding]::Unicode.GetBytes("$Entry`0"))
"next start, once: " + [Text.Encoding]::Unicode.GetString([Efi]::Get("LoaderEntryOneShot", $guid)).TrimEnd([char]0)
