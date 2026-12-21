# This function runs in the original MXC shell. No Host broker, script
# parsing, fallback, or change to the caller's process working directory.
if ($PSVersionTable.PSVersion.Major -ge 7) {
    $script:AchbitLaunchRoot = [Environment]::CurrentDirectory
    function Invoke-AchbitNative {
        [CmdletBinding(PositionalBinding=$false)]
        param(
            [Parameter(Mandatory)][string]$WorkingDirectory,
            [Parameter(Mandatory)][string]$FilePath,
            [AllowEmptyCollection()][AllowEmptyString()][string[]]$ArgumentList = @()
        )
        if (![IO.Path]::IsPathFullyQualified($FilePath) -or [IO.Path]::GetExtension($FilePath) -ine '.exe') {
            throw 'Invoke-AchbitNative requires an absolute executable path ending in .exe.'
        }

        # Walk only literal subdirectories. Do not query parent attributes
        # or resolve an external target through the FileSystem provider.
        $dir = $script:AchbitLaunchRoot
        $relative = $WorkingDirectory.Replace('/', '\')
        $prefix = $dir.TrimEnd('\') + '\'
        if ($relative.Equals($dir, [StringComparison]::OrdinalIgnoreCase)) {
            $relative = '.'
        } elseif ($relative.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
            $relative = $relative.Substring($prefix.Length)
        }
        if ($relative.StartsWith('\') -or $relative.Contains(':')) {
            throw 'WorkingDirectory must be inside the workspace.'
        }
        foreach ($part in $relative.Split('\')) {
            if (!$part -or $part -eq '.') { continue }
            if ($part -eq '..' -or $part.EndsWith('.') -or $part.EndsWith(' ') -or $part.IndexOfAny([IO.Path]::GetInvalidFileNameChars()) -ge 0) {
                throw 'WorkingDirectory requires literal workspace components without parent traversal.'
            }
            $dir = [IO.Path]::Combine($dir, $part)
            $attributes = [IO.File]::GetAttributes($dir)
            if (!($attributes -band [IO.FileAttributes]::Directory) -or ($attributes -band [IO.FileAttributes]::ReparsePoint)) {
                throw 'WorkingDirectory must be an existing directory without redirection.'
            }
        }

        $info = [Diagnostics.ProcessStartInfo]::new()
        $info.UseShellExecute = $false
        $info.FileName = $FilePath
        $info.WorkingDirectory = $dir
        foreach ($arg in $ArgumentList) { $info.ArgumentList.Add($arg) }
        $child = [Diagnostics.Process]::Start($info)
        try {
            $child.WaitForExit()
            $global:LASTEXITCODE = $child.ExitCode
        } finally {
            $child.Dispose()
        }
    }
}
