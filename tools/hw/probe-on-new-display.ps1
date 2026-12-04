# Draws motion_probe on every display that appears while this runs, until the display
# disappears or this helper exits: the laptop's virtual display during rust/release/smoke.ps1,
# which needs motion at twice the stream's rate for the whole session (the host sends a frame
# only when the picture changes).
#   pwsh tools/hw/probe-on-new-display.ps1 -Minutes 5 -Out <dir>
param([int]$Minutes = 5, [Parameter(Mandatory)][string]$Out, [int]$Hz = 240)
$probe = 'C:\src\butterpollo-release\fixtures\motion_probe.exe'
New-Item -ItemType Directory -Force $Out | Out-Null

# Query live attached displays in-process via Win32 GDI: avoids System.Windows.Forms'
# stale screen cache without spawning a fresh powershell.exe + WinForms stack every 400 ms
# (which stalled DWM on exclusive virtual displays by 30-50 ms per poll).
Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class LiveDisplays {
    private const int DISPLAY_DEVICE_ATTACHED_TO_DESKTOP = 0x1;
    private const int ENUM_CURRENT_SETTINGS = -1;

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct DISPLAY_DEVICEW {
        public int cb;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)]
        public string DeviceName;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)]
        public string DeviceString;
        public int StateFlags;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)]
        public string DeviceID;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)]
        public string DeviceKey;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct DEVMODEW {
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)]
        public string dmDeviceName;
        public short dmSpecVersion;
        public short dmDriverVersion;
        public short dmSize;
        public short dmDriverExtra;
        public int dmFields;
        public int dmPositionX;
        public int dmPositionY;
        public int dmDisplayOrientation;
        public int dmDisplayFixedOutput;
        public short dmColor;
        public short dmDuplex;
        public short dmYResolution;
        public short dmTTOption;
        public short dmCollate;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)]
        public string dmFormName;
        public short dmLogPixels;
        public int dmBitsPerPel;
        public int dmPelsWidth;
        public int dmPelsHeight;
        public int dmDisplayFlags;
        public int dmDisplayFrequency;
        public int dmICMMethod;
        public int dmICMIntent;
        public int dmMediaType;
        public int dmDitherType;
        public int dmReserved1;
        public int dmReserved2;
        public int dmPanningWidth;
        public int dmPanningHeight;
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern bool EnumDisplayDevicesW(string lpDevice, uint iDevNum, ref DISPLAY_DEVICEW lpDisplayDevice, uint dwFlags);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern bool EnumDisplaySettingsW(string lpszDeviceName, int iModeNum, ref DEVMODEW lpDevMode);

    public static string[] List() {
        var result = new List<string>();
        var dd = new DISPLAY_DEVICEW();
        dd.cb = Marshal.SizeOf(typeof(DISPLAY_DEVICEW));
        for (uint i = 0; EnumDisplayDevicesW(null, i, ref dd, 0); i++) {
            if ((dd.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP) != 0) {
                var dm = new DEVMODEW();
                dm.dmSize = (short)Marshal.SizeOf(typeof(DEVMODEW));
                if (EnumDisplaySettingsW(dd.DeviceName, ENUM_CURRENT_SETTINGS, ref dm)) {
                    result.Add(dd.DeviceName + "|" + dm.dmPelsWidth + "x" + dm.dmPelsHeight);
                } else {
                    result.Add(dd.DeviceName + "|0x0");
                }
            }
            dd = new DISPLAY_DEVICEW();
            dd.cb = Marshal.SizeOf(typeof(DISPLAY_DEVICEW));
        }
        return result.ToArray();
    }
}
"@

$list = { @([LiveDisplays]::List()) }
$probeSeconds = [Math]::Max(180, $Minutes * 60)
$known = @(& $list | ForEach-Object { ($_ -split '\|')[0] })
"{0:HH:mm:ss} displays at start: {1}" -f (Get-Date), ($known -join ', ')
$end = (Get-Date).AddMinutes($Minutes)
$running = @{}
while ((Get-Date) -lt $end) {
    $now = @(& $list)
    $names = @($now | ForEach-Object { ($_ -split '\|')[0] })
    foreach ($entry in $now) {
        $name = ($entry -split '\|')[0]
        if ($known -notcontains $name -and -not ($running[$name] -and -not $running[$name].HasExited)) {
            $json = Join-Path $Out ("probe-{0:HHmmss}.json" -f (Get-Date))
            $running[$name] = Start-Process $probe -ArgumentList $name, $probeSeconds, $json, $Hz, 128 -PassThru -WindowStyle Hidden
            "{0:HH:mm:ss} probe on {1}" -f (Get-Date), $entry
        }
    }
    foreach ($name in @($running.Keys)) {
        if ($names -notcontains $name -and -not $running[$name].HasExited) {
            Stop-Process -Id $running[$name].Id -Force -ErrorAction SilentlyContinue
            "{0:HH:mm:ss} {1} is gone, probe stopped" -f (Get-Date), $name
        }
    }
    Start-Sleep -Milliseconds 100
}
foreach ($p in $running.Values) { if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue } }
"{0:HH:mm:ss} done" -f (Get-Date)
