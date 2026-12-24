# TrafficMonitorRust

**Free and open-source Windows 11 taskbar and desktop monitor**, written in Rust.
The application source is released under the **MIT License**. You can use,
modify and redistribute it at no charge, subject to the license and third-party
notices. No subscription, activation or paid edition is required.

TrafficMonitorRust is an independent project inspired by
[TrafficMonitor](https://github.com/zhongyang219/TrafficMonitor). It is not an
official TrafficMonitor release. The original project is maintained by
zhongyang219 and uses the Anti 996 License 1.0 (Draft); this independent
project does not claim to relicense the original code.

## Functions

| **Functions** | **Standard Version** |
| --- | --- |
| Internet speed monitoring | ✔ Download / upload; configurable B/s, KiB/s, MB/s, Mbps, Kbps and more |
| CPU and RAM usage monitoring | ✔ |
| CPU and GPU temperature | ✔ With available hardware sensors and drivers; CPU uses LibreHardwareMonitorLib.dll |
| Windows 11 taskbar display | ✔ Enabled by default; two-row compact layout, fixed-width cells, configurable metrics |
| Main window at launch | Hidden by default; open from the tray icon or taskbar menu |
| City name and current outdoor temperature | ✔ Weather lookup (Internet connection required), °C / °F |
| Network connection details | ✔ Automatic/manual network adapter selection |
| Taskbar font customization | ✔ Installed Windows fonts, size and language-aware fallback |
| Display languages | English (default), 简体中文, 繁體中文, Tiếng Việt, 日本語, 한국어 |
| Change the skin of the main window | Light / Dark; transparent background is supported on the taskbar overlay |
| Start with Windows | ✔ Optional, off by default |
| Administrator privilege required | **No for the main application.** Windows may request UAC for the separate CPU/motherboard sensor helper. |
| Free / open source | ✔ MIT for application source; third-party licenses apply to bundled dependencies |

**Appearance note:** The main window currently offers light and dark themes;
*transparent background applies to the taskbar display*, not the whole main
window. Sensor temperatures may show `--` when a sensor is unavailable.

### Default startup behavior

On a fresh installation, launching `TrafficMonitorRust.exe` **shows the live
metrics on the Windows 11 taskbar and keeps the main desktop window hidden**.
The app continues monitoring in the background. Click its notification-area
(tray) icon, or use the taskbar readout's right-click menu → **Show window**, to
open the main window. Close the main window to hide it again without stopping
monitoring; use **Exit** to quit. The **Start with Windows** option remains off
by default and can be enabled separately.

Previously saved settings are preserved. If you had turned off **Show on
Windows 11 taskbar**, re-enable it once from the tray menu; the program will
remember your choice. If Windows Explorer cannot register a tray icon, the
main window may appear as a recovery fallback so the app is not inaccessible.

## Minimal disk activity

Normal monitoring does **not** create system logs, `cpu-sensor-bridge.log`,
rolling diagnostics, or sensor snapshot files. The elevated sensor helper sends
readings in memory using a **local-only `127.0.0.1` connection**, updated roughly
every five seconds, and exits when monitoring is no longer required. This
connection never listens on the LAN/Internet and is not a Windows service.

The application keeps the daily traffic totals in memory while monitoring.
`traffic-history.csv` is saved **on pause, local day rollover or clean exit**,
not every minute. A crash or forced termination may lose unsaved traffic
history. `settings.ini` is saved only when settings change. CSV exports are
written **only if you select Export history**. The city weather feature uses
an online API, independently of the local sensor connection.

Data files, when needed, are located under:

```text
%LOCALAPPDATA%\TrafficMonitorRust\
  settings.ini
  traffic-history.csv
  exports\               (only when explicitly requested)
```

The application does not remove pre-existing log files produced by older
installations. You may delete an old `cpu-sensor-bridge.log` after exiting the
old application; the new build will not create it again.

## Build from source (Windows 10/11 x64)

Prerequisites: Rust (MSVC toolchain), Visual Studio Build Tools with C++ and
Windows SDK, Windows PowerShell, and the .NET Framework 4.x C# compiler.
For CPU monitoring, provide your own trusted copy of
`LibreHardwareMonitorLib.dll` and its required dependencies from a working
TrafficMonitor/LibreHardwareMonitor installation.

Open CMD or PowerShell in the project folder and run:

```bat
cargo test --locked --lib
build-release.bat "C:\Path\To\Original\TrafficMonitor"
```

The build does not require or generate a separate project notice file.
The `dist` folder contains `README.md`, `LICENSE.txt` and the applicable
library license text under `licenses/`. Do not remove those license texts
when publishing compiled releases.

This produces **`dist\TrafficMonitorRust.exe`** together with the optional
sensor service, manual probe helper and the managed DLL dependencies. Keep
these files together if using CPU temperature. To build only the Rust GUI:

```bat
cargo build --release --locked --bin traffic-monitor-rs
```

The GUI binary alone monitors network/CPU usage/RAM and can display NVIDIA GPU
temperature through the installed NVIDIA driver. To read CPU temperature it
**needs the companion sensor service and DLLs**. The main application runs
without Administrator privileges. Enabling CPU temperature may show a Windows
UAC prompt for `TrafficMonitorRustSensorService.exe`. The prompt is a normal
Windows security check and must be approved to read protected sensors.

To inspect available hardware sensors without writing a log file, manually
run `scripts\probe-direct-sensor.bat` (run as Administrator if required).
The results are printed to the console and are not saved automatically.

## License

The TrafficMonitorRust application source is licensed under **MIT**; see
[LICENSE](LICENSE). It is an independent project inspired by
[TrafficMonitor by zhongyang219](https://github.com/zhongyang219/TrafficMonitor),
which is separately licensed under the **Anti 996 License 1.0 (Draft)**.
This project does not claim to relicense the upstream project. Any
upstream material incorporated in future must retain its original notices
and comply with its own license.

For CPU and motherboard temperatures, the optional
[LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor)
library (`LibreHardwareMonitorLib.dll`) uses **MPL-2.0**; see
[`licenses/LibreHardwareMonitor-MPL-2.0.txt`](licenses/LibreHardwareMonitor-MPL-2.0.txt).
If distributing a compiled build with this DLL, make its corresponding
MPL-covered source code accessible and preserve any applicable copyright
and license notices. Additional DLLs copied from a user-provided installation
may have their own licenses, so review them before public redistribution.
See [LibreHardwareMonitor upstream third-party notices](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/blob/master/THIRD-PARTY-NOTICES.txt).
Applicable license texts for the other dependencies are also kept under
`licenses/`. Attribution is included here instead of a separate notice file.

**Build status:** This source package has been statically checked, but the
Windows Rust/C# binaries and hardware-sensor runtime have not been built or
verified in the authoring environment. Test the release on Windows before
distributing it broadly.
