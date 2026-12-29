#Requires -Version 7
# Installs a setup on a GitHub runner, then installs it again over a gozler.exe
# that was created but never let to run. That is what a shell leaves behind when
# it is ended while it starts a search. It locks its file and closes for nobody,
# and an update once asked the person to close it, in a loop. A gozler-ui.exe
# in the same state stands for a window that Setup cannot ask to exit, such as
# a test's window on another desktop, whose file an update once failed to
# replace. A window with --data-dir on this desktop has to exit on request,
# because ending it would stop its file operations without the Exit question.
# Its Settings dialog is open, which once made an update stop.
param(
    [Parameter(Mandatory)]
    [string] $Setup
)

$ErrorActionPreference = 'Stop'

function Install-Gozler([string] $Name) {
    $log = Join-Path $env:RUNNER_TEMP "$Name.log"
    $run = Start-Process -FilePath $Setup -PassThru -ArgumentList `
        '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=`"$log`""
    if (-not $run.WaitForExit(180000)) {
        Get-Content $log -Tail 40
        throw "$Name did not end in 3 minutes."
    }
    if ($run.ExitCode -ne 0) {
        Get-Content $log -Tail 40
        throw "$Name failed with exit code $($run.ExitCode)."
    }
    if ((Get-Service gozler).Status -ne 'Running') { throw "$Name left the service stopped." }
}

Add-Type @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

public static class Suspended {
    [StructLayout(LayoutKind.Sequential)]
    struct Startup {
        public int Size;
        public IntPtr Reserved, Desktop, Title;
        public int X, Y, Width, Height, Columns, Rows, Fill, Flags;
        public short Show, Reserved2;
        public IntPtr Reserved3, Input, Output, Error;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct Created { public IntPtr Process, Thread; public int ProcessId, ThreadId; }

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CreateProcessW(string file, StringBuilder command, IntPtr process,
        IntPtr thread, bool inherit, uint flags, IntPtr environment, string folder,
        ref Startup startup, out Created created);

    public static int Start(string file) {
        const uint CREATE_SUSPENDED = 4;
        var startup = new Startup { Size = Marshal.SizeOf<Startup>() };
        if (!CreateProcessW(file, null, IntPtr.Zero, IntPtr.Zero, false, CREATE_SUSPENDED,
            IntPtr.Zero, null, ref startup, out var created)) throw new Win32Exception();
        return created.ProcessId;
    }
}

public static class Window {
    [DllImport("user32.dll", SetLastError = true)]
    public static extern bool PostMessageW(IntPtr window, uint message, IntPtr w, IntPtr l);

    [DllImport("user32.dll")]
    public static extern bool IsWindowEnabled(IntPtr window);
}
'@

Install-Gozler 'install'
$program = Join-Path $env:ProgramFiles 'Gozler\gozler.exe'
$id = [Suspended]::Start($program)
$windowProgram = Join-Path $env:ProgramFiles 'Gozler\gozler-ui.exe'
$window = [Suspended]::Start($windowProgram)
$data = New-Item -ItemType Directory (Join-Path $env:RUNNER_TEMP 'window-data')
$asked = Start-Process -FilePath $windowProgram -PassThru -ArgumentList '--data-dir', "`"$data`""
# Keeps the exit code readable after the process has ended.
$null = $asked.Handle
for ($i = 0; $i -lt 300 -and $asked.MainWindowHandle -eq 0; $i++) {
    if ($asked.HasExited) { throw "The test window ended by itself with code $($asked.ExitCode)." }
    Start-Sleep -Milliseconds 100
    $asked.Refresh()
}
if ($asked.MainWindowHandle -eq 0) { throw 'The test window did not open in 30 seconds.' }
$main = $asked.MainWindowHandle
# File > Settings…, by the ID that MenuItem::id in commands.rs gives it.
$commands = Get-Content -Raw (Join-Path $PSScriptRoot '..\crates\gozler-ui\src\core\commands.rs')
if ($commands -notmatch '(?s)const ALL: \[CommandId; \d+\] = \[(.*?)\];') { throw 'commands.rs has no CommandId::ALL.' }
$place = [array]::IndexOf(@([regex]::Matches($Matches[1], 'CommandId::(\w+)').ForEach({ $_.Groups[1].Value })), 'Settings')
if ($place -lt 0) { throw 'CommandId::ALL has no Settings.' }
$WM_COMMAND = 0x0111
if (-not [Window]::PostMessageW($main, $WM_COMMAND, [IntPtr](0x100 + $place), [IntPtr]::Zero)) {
    throw 'The test window did not take the Settings command.'
}
# Windows disables a window while its dialog is open.
for ($i = 0; $i -lt 300 -and [Window]::IsWindowEnabled($main); $i++) { Start-Sleep -Milliseconds 100 }
if ([Window]::IsWindowEnabled($main)) { throw 'Settings did not open in 30 seconds.' }
# A copy elsewhere is another program's business, so it has to survive.
$copy = Join-Path $env:RUNNER_TEMP 'gozler.exe'
Copy-Item $program $copy
$other = [Suspended]::Start($copy)
Install-Gozler 'update'
if (Get-Process -Id $id -ErrorAction Ignore) { throw 'The update left the stuck search running.' }
if (Get-Process -Id $window -ErrorAction Ignore) { throw 'The update left the stuck window running.' }
if (-not $asked.HasExited) { throw 'The update left the test window running.' }
# Setup ends a process with code 1.
if ($asked.ExitCode -ne 0) { throw "The update did not let the test window exit: code $($asked.ExitCode)." }
if (-not (Get-Process -Id $other -ErrorAction Ignore)) { throw 'The update ended a gozler.exe of another folder.' }
Stop-Process -Id $other -Force
Write-Host 'The update closed Settings and let the test window exit, ended the stuck search and the stuck window, and replaced their files.'
