using System;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Windows.Forms;
using Microsoft.Win32;

static class Program
{
    private const string PayloadResource = "SasoriPayload.zip";
    private const string InstallKey = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\Sasori";

    [STAThread]
    static int Main(string[] args)
    {
        bool silent = false;
        bool noLaunch = false;
        bool uninstall = false;
        foreach (string arg in args)
        {
            string value = arg.ToLowerInvariant();
            if (value == "--silent" || value == "/s") silent = true;
            if (value == "--no-launch") noLaunch = true;
            if (value == "--uninstall") uninstall = true;
        }
        try
        {
            if (uninstall) return Uninstall(silent);
            return Install(silent, noLaunch);
        }
        catch (Exception error)
        {
            Report("Sasori setup failed: " + error.Message, silent, true);
            return 1;
        }
    }

    static string Destination
    {
        get
        {
            string local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
            return Path.Combine(Path.Combine(local, "Programs"), "Sasori");
        }
    }

    static int Install(bool silent, bool noLaunch)
    {
        Assembly assembly = Assembly.GetExecutingAssembly();
        using (Stream payload = assembly.GetManifestResourceStream(PayloadResource))
        {
            if (payload == null) throw new InvalidOperationException("The installer payload is missing.");
            string destination = Destination;
            string parent = Path.GetDirectoryName(destination);
            Directory.CreateDirectory(parent);
            string suffix = Guid.NewGuid().ToString("N");
            string staging = destination + ".install-" + suffix;
            string backup = destination + ".old-" + suffix;
            bool movedOld = false;
            bool installed = false;
            try
            {
                Directory.CreateDirectory(staging);
                using (ZipArchive archive = new ZipArchive(payload, ZipArchiveMode.Read))
                {
                    foreach (ZipArchiveEntry entry in archive.Entries)
                    {
                        string relative = entry.FullName.Replace('/', Path.DirectorySeparatorChar);
                        if (string.IsNullOrEmpty(relative) || relative.EndsWith(Path.DirectorySeparatorChar.ToString())) continue;
                        string target = Path.GetFullPath(Path.Combine(staging, relative));
                        if (!target.StartsWith(Path.GetFullPath(staging), StringComparison.OrdinalIgnoreCase))
                            throw new InvalidOperationException("The installer payload contains an invalid path.");
                        string directory = Path.GetDirectoryName(target);
                        if (!string.IsNullOrEmpty(directory)) Directory.CreateDirectory(directory);
                        entry.ExtractToFile(target, true);
                    }
                }
                if (Directory.Exists(destination))
                {
                    try
                    {
                        Directory.Move(destination, backup);
                        movedOld = true;
                    }
                    catch (Exception error)
                    {
                        throw new InvalidOperationException("Close Sasori before installing the update. " + error.Message);
                    }
                }
                try
                {
                    Directory.Move(staging, destination);
                }
                catch
                {
                    if (movedOld && !Directory.Exists(destination)) Directory.Move(backup, destination);
                    throw;
                }
                installed = true;
            }
            finally
            {
                if (Directory.Exists(staging))
                {
                    try { Directory.Delete(staging, true); } catch { }
                }
                if (installed && movedOld && Directory.Exists(backup))
                {
                    try { Directory.Delete(backup, true); } catch { }
                }
            }
            string exe = Path.Combine(destination, "Sasori.exe");
            if (!File.Exists(exe)) throw new InvalidOperationException("Sasori.exe was not extracted.");
            CreateShortcut(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), "Sasori.lnk"), exe, destination);
            string desktop = Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory);
            if (!string.IsNullOrEmpty(desktop))
                CreateShortcut(Path.Combine(desktop, "Sasori.lnk"), exe, destination);
            RegisterUninstall(destination, exe);
            if (!noLaunch)
            {
                ProcessStartInfo start = new ProcessStartInfo();
                start.FileName = exe;
                start.WorkingDirectory = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
                start.UseShellExecute = true;
                try { Process.Start(start); } catch { }
            }
            Report("Sasori " + BuildInfo.Version + " (" + BuildInfo.Arch + ") installed.\n\nLocation: " + destination, silent, false);
            return 0;
        }
    }

    static int Uninstall(bool silent)
    {
        string destination = Destination;
        if (Directory.Exists(destination))
        {
            try { Directory.Delete(destination, true); }
            catch (Exception error)
            {
                Report("Close Sasori before uninstalling.\n\n" + error.Message, silent, true);
                return 1;
            }
        }
        string menu = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), "Sasori.lnk");
        string desktop = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), "Sasori.lnk");
        try { if (File.Exists(menu)) File.Delete(menu); } catch { }
        try { if (File.Exists(desktop)) File.Delete(desktop); } catch { }
        try { Registry.CurrentUser.DeleteSubKeyTree(InstallKey, false); } catch { }
        Report("Sasori was uninstalled.", silent, false);
        return 0;
    }

    static void CreateShortcut(string path, string exe, string destination)
    {
        string directory = Path.GetDirectoryName(path);
        if (!string.IsNullOrEmpty(directory)) Directory.CreateDirectory(directory);
        Type shellType = Type.GetTypeFromProgID("WScript.Shell");
        if (shellType == null) return;
        object shell = Activator.CreateInstance(shellType);
        object shortcut = shellType.InvokeMember("CreateShortcut", BindingFlags.InvokeMethod, null, shell, new object[] { path });
        Type shortcutType = shortcut.GetType();
        shortcutType.InvokeMember("TargetPath", BindingFlags.SetProperty, null, shortcut, new object[] { exe });
        shortcutType.InvokeMember("WorkingDirectory", BindingFlags.SetProperty, null, shortcut, new object[] { Environment.GetFolderPath(Environment.SpecialFolder.UserProfile) });
        shortcutType.InvokeMember("Description", BindingFlags.SetProperty, null, shortcut, new object[] { "Sasori, a desktop front-end for herdr-core" });
        shortcutType.InvokeMember("IconLocation", BindingFlags.SetProperty, null, shortcut, new object[] { exe + ",0" });
        shortcutType.InvokeMember("Save", BindingFlags.InvokeMethod, null, shortcut, null);
        Marshal.FinalReleaseComObject(shortcut);
        Marshal.FinalReleaseComObject(shell);
    }

    static void RegisterUninstall(string destination, string exe)
    {
        using (RegistryKey key = Registry.CurrentUser.CreateSubKey(InstallKey))
        {
            if (key == null) return;
            key.SetValue("DisplayName", "Sasori");
            key.SetValue("DisplayVersion", BuildInfo.Version);
            key.SetValue("Publisher", "Sasori");
            key.SetValue("InstallLocation", destination);
            key.SetValue("DisplayIcon", exe + ",0");
            key.SetValue("UninstallString", "powershell.exe -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File \"" + Path.Combine(destination, "Uninstall-Sasori.ps1") + "\"");
            key.SetValue("NoModify", 1, RegistryValueKind.DWord);
            key.SetValue("NoRepair", 1, RegistryValueKind.DWord);
            long size = 0;
            try
            {
                foreach (FileInfo file in new DirectoryInfo(destination).GetFiles("*", SearchOption.AllDirectories))
                    size += file.Length;
            }
            catch { }
            if (size > 0) key.SetValue("EstimatedSize", (int)(size / 1024), RegistryValueKind.DWord);
        }
    }

    static void Report(string message, bool silent, bool error)
    {
        if (silent) return;
        MessageBox.Show(message, "Sasori", MessageBoxButtons.OK, error ? MessageBoxIcon.Error : MessageBoxIcon.Information);
    }
}
