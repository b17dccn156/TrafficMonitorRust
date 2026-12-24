// Uses the user's own LibreHardwareMonitorLib.dll from a trusted installed
// TrafficMonitor/LibreHardwareMonitor folder. No raw port I/O or custom driver.
// Requires .NET Framework and the managed assembly's accompanying dependencies.
using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Threading;
using LibreHardwareMonitor.Hardware;

internal static class SensorBridge
{
    private sealed class Reading
    {
        internal string Category;
        internal string Path;
        internal string Name;
        internal float? Value;
    }

    private static string Clean(string text)
    {
        return (text ?? "").Replace('|', '/').Replace('\r', ' ').Replace('\n', ' ').Trim();
    }

    private static bool Valid(float? value)
    {
        return value.HasValue && !float.IsNaN(value.Value) &&
            !float.IsInfinity(value.Value) && value.Value >= -20f && value.Value <= 125f;
    }

    private static void Walk(IHardware hardware, string parentCategory, string parentPath,
        List<Reading> readings, List<string> errors)
    {
        string category = parentCategory;
        if (hardware.HardwareType == HardwareType.Cpu)
            category = "CPU";
        else if (hardware.HardwareType == HardwareType.Motherboard)
            category = "Motherboard";
        else if (hardware.HardwareType == HardwareType.GpuNvidia ||
                 hardware.HardwareType == HardwareType.GpuAmd ||
                 hardware.HardwareType == HardwareType.GpuIntel)
            category = "GPU";

        // Do not mislabel other devices (memory/SSD) as motherboard sensors.
        string path = (parentPath.Length == 0 ? "" : parentPath + " / ") + Clean(hardware.Name);
        try { hardware.Update(); }
        catch (Exception e) {
            errors.Add(Clean(path + ": " + e.GetType().Name + " " + e.Message));
            // A broken SuperIO update must not discard already detected CPU sensors.
        }
        foreach (ISensor sensor in hardware.Sensors)
        {
            if (sensor.SensorType != SensorType.Temperature)
                continue;
            Reading reading = new Reading();
            reading.Category = category;
            reading.Name = Clean(sensor.Name);
            reading.Path = path + " / " + reading.Name;
            reading.Value = sensor.Value;
            readings.Add(reading);
        }
        foreach (IHardware sub in hardware.SubHardware)
            Walk(sub, category, path, readings, errors);
    }

    private static List<Reading> Capture(Computer computer, List<string> errors)
    {
        List<Reading> all = new List<Reading>();
        foreach (IHardware hardware in computer.Hardware)
            Walk(hardware, "Other", "", all, errors);
        return all;
    }

    private static bool LooksLikeMotherboardCpu(string name)
    {
        string n = name.ToLowerInvariant();
        if (n.Contains("vrm") || n.Contains("mos") || n.Contains("chipset") ||
            n.Contains("pch") || n.Contains("system") || n.Contains("ambient") ||
            n.Contains("aux") || n.Contains("gpu") || n.Contains("water") ||
            n.Contains("dram") || n.Contains("memory"))
            return false;
        return n.Contains("cpu") || n.Contains("socket") ||
               n.Contains("tctl") || n.Contains("tdie") || n.Contains("peci");
    }

    private static int MotherboardScore(Reading reading)
    {
        if (reading.Category != "Motherboard" || !Valid(reading.Value) || !LooksLikeMotherboardCpu(reading.Name))
            return 0;
        string n = reading.Name.ToLowerInvariant();
        if (n == "cpu" || n == "cpu temp" || n == "cpu temperature") return 100;
        if (n.Contains("cpu package") || n.Contains("tctl") || n.Contains("tdie")) return 95;
        if (n.Contains("cpu socket") || n.Contains("socket")) return 90;
        if (n.Contains("cpu peci") || n.Contains("peci")) return 85;
        return 70;
    }

    private static Reading SelectCpu(List<Reading> readings, string overridePath)
    {
        // Manual override is an exact path shown by --scan, never a fuzzy guess.
        if (!String.IsNullOrEmpty(overridePath))
            foreach (Reading reading in readings)
                if ((reading.Category == "CPU" || reading.Category == "Motherboard") &&
                    Valid(reading.Value) && String.Equals(reading.Path, overridePath, StringComparison.OrdinalIgnoreCase))
                    return reading;

        // A whole-processor reading is preferred to the temperature of an
        // individual CCD. On this Ryzen 9 9950X3D, LibreHardwareMonitor calls
        // it "Core (Tctl/Tdie)". This is the thermal-control/die reading,
        // not the average of its two CCDs and not the CPU socket thermistor.
        Reading firstCpu = null;
        Reading coreAverage = null;
        Reading package = null;
        foreach (Reading reading in readings)
        {
            if (reading.Category != "CPU" || !Valid(reading.Value)) continue;
            if (firstCpu == null) firstCpu = reading;
            string n = reading.Name.ToLowerInvariant();
            if (n.Contains("tctl/tdie") || n.Contains("tctl / tdie") ||
                n == "cpu (tctl/tdie)") return reading;
            if (coreAverage == null && n == "core average") coreAverage = reading;
            if (package == null && (n.Contains("cpu package") || n == "package" || n == "core (tdie)"))
                package = reading;
        }
        if (coreAverage != null) return coreAverage;
        if (package != null) return package;
        if (firstCpu != null) return firstCpu;

        // Only if LHM exposes no usable CPU sensor, search motherboard's
        // SuperIO/EmbeddedController subtree for an explicitly CPU-labeled temp.
        Reading chosen = null;
        int score = 0;
        foreach (Reading reading in readings)
        {
            int candidateScore = MotherboardScore(reading);
            if (candidateScore > score) { chosen = reading; score = candidateScore; }
        }
        return chosen;
    }

    private static Reading SelectGpu(List<Reading> readings)
    {
        Reading firstGpu = null;
        foreach (Reading reading in readings)
        {
            if (reading.Category != "GPU" || !Valid(reading.Value)) continue;
            if (firstGpu == null) firstGpu = reading;
            if (String.Equals(reading.Name, "GPU Core", StringComparison.OrdinalIgnoreCase))
                return reading;
        }
        return firstGpu;
    }

    private static string Format(Reading reading)
    {
        return reading == null || !Valid(reading.Value) ? "-" : reading.Value.Value.ToString("F2", CultureInfo.InvariantCulture);
    }

    private static string ReadOverride()
    {
        string path = Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "cpu-sensor.txt");
        try { return File.Exists(path) ? File.ReadAllText(path).Trim().Trim('\uFEFF') : ""; }
        catch { return ""; }
    }

    private static void RespondError(Exception error)
    {
        Console.WriteLine("ERR|" + Clean(error.GetType().Name + ": " + error.Message));
        Console.Out.Flush();
    }

    private static void Scan(Computer computer, string overridePath)
    {
        List<string> errors = new List<string>();
        List<Reading> readings = Capture(computer, errors);
        // Reuse the exact names/paths for optional cpu-sensor.txt selection.
        Console.WriteLine("INFO|Assembly=" + Clean(typeof(Computer).Assembly.FullName));
        Console.WriteLine("INFO|64-bit=" + (IntPtr.Size == 8 ? "yes" : "no"));
        foreach (Reading reading in readings)
            Console.WriteLine("SENSOR|" + reading.Category + "|" + Clean(reading.Path) + "|" + Format(reading));
        foreach (string error in errors)
            Console.WriteLine("WARN|" + Clean(error));
        Reading selected = SelectCpu(readings, overridePath);
        Console.WriteLine("SELECTED|" + (selected == null ? "-" : selected.Category + " / " + Clean(selected.Path)) + "|" + Format(selected));
        if (selected == null)
            Console.WriteLine("INFO|No CPU or explicitly CPU-labeled motherboard temperature is available. Check hardware access, DLL dependencies and permissions.");
        Console.WriteLine("END");
        Console.Out.Flush();
    }

    // The elevated helper streams temperatures over localhost only. No disk
    // snapshot, temporary file or log is created during monitoring.
    private static bool IsDisconnected(TcpClient client)
    {
        try { return client.Client.Poll(0, SelectMode.SelectRead) && client.Available == 0; }
        catch (SocketException) { return true; }
        catch (ObjectDisposedException) { return true; }
    }

    private static void RunService(string[] args)
    {
        if (args.Length != 6) return;
        int parentPid, port;
        if (!int.TryParse(args[1], NumberStyles.None, CultureInfo.InvariantCulture, out parentPid) || parentPid <= 0)
            return;
        string session = args[2];
        if (session.Length < 16 || session.Length > 64) return;
        foreach (char c in session)
            if (!((c >= 'a' && c <= 'f') || (c >= '0' && c <= '9'))) return;
        if (!int.TryParse(args[3], NumberStyles.None, CultureInfo.InvariantCulture, out port) || port <= 0 || port > 65535)
            return;
        bool wantCpu = args[4] == "1";
        bool wantGpu = args[5] == "1";
        if ((!wantCpu && !wantGpu) ||
            (args[4] != "0" && args[4] != "1") ||
            (args[5] != "0" && args[5] != "1")) return;
        Computer computer = null;
        try
        {
            using (var client = new TcpClient(AddressFamily.InterNetwork))
            {
                client.NoDelay = true;
                client.Connect(IPAddress.Loopback, port);
                using (var writer = new StreamWriter(client.GetStream(), new UTF8Encoding(false)))
                {
                    writer.AutoFlush = true;
                    writer.WriteLine("HELLO|" + session);
                    try
                    {
                        var identity = System.Security.Principal.WindowsIdentity.GetCurrent();
                        var principal = new System.Security.Principal.WindowsPrincipal(identity);
                        if (!principal.IsInRole(System.Security.Principal.WindowsBuiltInRole.Administrator))
                        {
                            writer.WriteLine("ERR|CPU sensor service needs Administrator privileges");
                            return;
                        }
                        using (var parent = System.Diagnostics.Process.GetProcessById(parentPid))
                        {
                            DateTime parentStart = parent.StartTime;
                            computer = new Computer {
                                IsCpuEnabled = wantCpu,
                                IsGpuEnabled = wantGpu,
                                IsMotherboardEnabled = wantCpu
                            };
                            computer.Open();
                            string overridePath = ReadOverride();
                            var errors = new List<string>();
                            Capture(computer, errors);
                            Thread.Sleep(300);
                            while (!IsDisconnected(client))
                            {
                                if (parent.HasExited || parent.StartTime != parentStart) break;
                                try
                                {
                                    errors.Clear();
                                    List<Reading> readings = Capture(computer, errors);
                                    Reading cpu = wantCpu ? SelectCpu(readings, overridePath) : null;
                                    Reading gpu = wantGpu ? SelectGpu(readings) : null;
                                    if (wantCpu && cpu == null)
                                    {
                                        Thread.Sleep(250);
                                        errors.Clear();
                                        readings = Capture(computer, errors);
                                        cpu = SelectCpu(readings, overridePath);
                                        if (wantGpu) gpu = SelectGpu(readings);
                                    }
                                    writer.WriteLine("OK|" + Format(cpu) + "|" + Format(gpu));
                                }
                                catch (Exception error)
                                {
                                    writer.WriteLine("ERR|" + Clean(error.GetType().Name + ": " + error.Message));
                                }
                                // Check for parent exit/socket close without a disk stop file.
                                for (int t = 0; t < 20 && !IsDisconnected(client); ++t)
                                {
                                    if (parent.HasExited) break;
                                    Thread.Sleep(250);
                                }
                            }
                        }
                    }
                    catch (Exception error)
                    {
                        try { writer.WriteLine("ERR|" + Clean(error.GetType().Name + ": " + error.Message)); }
                        catch (IOException) { /* The parent has already disconnected. */ }
                    }
                }
            }
        }
        catch (Exception)
        {
            // Service cannot connect or was canceled. No persistent log by design.
        }
        finally
        {
            if (computer != null) { try { computer.Close(); } catch { } }
        }
    }

    public static void Main(string[] args)
    {
        if (args.Length > 0 && args[0] == "--service")
        {
            RunService(args);
            return;
        }
        bool wantCpu = Array.IndexOf(args, "--cpu") >= 0;
        bool wantGpu = Array.IndexOf(args, "--gpu") >= 0;
        bool scanOnly = Array.IndexOf(args, "--scan") >= 0;
        Computer computer = null;
        try
        {
            computer = new Computer {
                IsCpuEnabled = wantCpu,
                IsGpuEnabled = wantGpu,
                // Include motherboard/SuperIO hardware with explicitly CPU-labeled sensors.
                IsMotherboardEnabled = wantCpu
            };
            computer.Open();
            string overridePath = ReadOverride();
            if (scanOnly)
            {
                // Some chips return null on their first update after Open().
                List<string> warmupErrors = new List<string>();
                Capture(computer, warmupErrors);
                Thread.Sleep(250);
                Scan(computer, overridePath);
                return;
            }
            // Match the --scan diagnostic's warmup path. Some AMD and
            // Super-I/O sensors have no Value at the very first Update().
            // Previously --scan succeeded while the interactive READ protocol
            // could still return OK|-|- immediately after Computer.Open().
            if (wantCpu || wantGpu)
            {
                List<string> warmupErrors = new List<string>();
                Capture(computer, warmupErrors);
                Thread.Sleep(300);
            }
            string instruction;
            while ((instruction = Console.ReadLine()) != null)
            {
                if (instruction == "SCAN") { Scan(computer, overridePath); continue; }
                if (instruction != "READ") continue;
                try
                {
                    List<string> errors = new List<string>();
                    List<Reading> readings = Capture(computer, errors);
                    Reading cpu = wantCpu ? SelectCpu(readings, overridePath) : null;
                    Reading gpu = wantGpu ? SelectGpu(readings) : null;
                    if (wantCpu && cpu == null)
                    {
                        // Transient null on first update; do not continually
                        // sleep if readings are already available.
                        Thread.Sleep(250);
                        errors.Clear();
                        readings = Capture(computer, errors);
                        cpu = SelectCpu(readings, overridePath);
                        if (wantGpu) gpu = SelectGpu(readings);
                    }
                    Console.WriteLine("OK|" + Format(cpu) + "|" + Format(gpu));
                    Console.Out.Flush();
                }
                catch (Exception error) { RespondError(error); }
            }
        }
        catch (Exception error)
        {
            RespondError(error);
            if (scanOnly) { Console.WriteLine("END"); Console.Out.Flush(); }
        }
        finally
        {
            if (computer != null) {
                try { computer.Close(); } catch { /* exiting */ }
            }
        }
    }
}
