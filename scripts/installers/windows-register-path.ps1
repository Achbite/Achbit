# Explicit user PATH registration only. Unlike setup, this never installs a runtime.
param([Parameter(Mandatory=$true)][ValidateSet('status','install','remove')][string]$Action)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if ($Action -eq 'status') {
    $commands = Join-Path $root 'libexec\commands'
    function Test-CommandPath([string]$pathValue) {
        foreach ($entry in ($pathValue -split ';')) {
            if ([Environment]::ExpandEnvironmentVariables($entry.Trim('"')).TrimEnd('\') -ieq $commands) { return $true }
        }
        return $false
    }
    # Do not open writable keys (or create Software\Achbit) for an inspection.
    $saved = Test-CommandPath ([Environment]::GetEnvironmentVariable('Path', 'User'))
    $current = Test-CommandPath $env:PATH
    ConvertTo-Json -InputObject @($saved, $current) -Compress
    return
}
$environment = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
$installed = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Software\Achbit')
$installerRoot = if ($installed) { try { $installed.GetValue('InstallDir', '') } finally { $installed.Dispose() } }
# A portable copy has separate ownership and cannot remove the installer's entry.
$ownerPath = if ($installerRoot -ieq $root) { 'Software\Achbit' } else { 'Software\Achbit\PortableCommandPath' }
$owner = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($ownerPath)
try {
    $prior = $owner.GetValue('InstallDir', '')
    if ($prior -and $prior -ine $root) { throw "A different package owns command registration: $prior" }
    if ($Action -eq 'remove' -and !$prior) { return }
    if (!$prior) { $owner.SetValue('CommandPath','') }
    & (Join-Path $PSScriptRoot 'windows-command-path.ps1') $environment $owner $root -Remove:($Action -eq 'remove')
    if ($ownerPath -ne 'Software\Achbit') { $owner.SetValue('InstallDir', $(if ($Action -eq 'install') { $root } else { '' })) }
} finally { $owner.Dispose(); $environment.Dispose() }
Add-Type -Namespace Achbit -Name PathChange -MemberDefinition '[System.Runtime.InteropServices.DllImport("user32.dll", CharSet=System.Runtime.InteropServices.CharSet.Unicode)] public static extern System.IntPtr SendMessageTimeout(System.IntPtr h, uint msg, System.UIntPtr w, string area, uint flags, uint timeout, out System.UIntPtr result);'
$result = [UIntPtr]::Zero
[void][Achbit.PathChange]::SendMessageTimeout([IntPtr]0xffff,0x1a,[UIntPtr]::Zero,'Environment',2,1000,[ref]$result)
