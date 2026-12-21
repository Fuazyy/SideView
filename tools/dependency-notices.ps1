#requires -Version 7.0
# Run after cargo fetch. Uses the current Cargo cache and the checked-in lockfile.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$project = Split-Path -Parent $PSScriptRoot
$platform = 'x86_64-pc-windows-gnu'
Push-Location -LiteralPath $project
try {
    $metadata = cargo metadata --offline --locked --format-version 1 --filter-platform $platform
    if ($LASTEXITCODE -ne 0) { throw 'Could not resolve locked dependencies from the local cache.' }
    $graph = $metadata | ConvertFrom-Json
} finally {
    Pop-Location
}

# Include build and proc-macro crates as well as the normal dependency tree.
$packages = @($graph.packages | Where-Object { $_.id -ne $graph.resolve.root } | Sort-Object name, version)
$utf8 = [Text.UTF8Encoding]::new($false, $true)
$index = [Text.StringBuilder]::new()
$numbers = [Collections.Generic.Dictionary[string,int]]::new([StringComparer]::Ordinal)
$texts = [Collections.Generic.List[string]]::new()

function Add-NoticeText([string] $name, [string] $text) {
    if ([string]::IsNullOrWhiteSpace($text) -or $text.Contains([char]0)) {
        throw "Invalid notice in $name"
    }
    if (-not $numbers.ContainsKey($text)) {
        $texts.Add($text)
        $numbers.Add($text, $texts.Count)
    }
    [void]$index.AppendLine(('    [{0:000}] {1}' -f $numbers[$text], $name))
}

# Some dual-licensed crates omit their license files from the registry
# archive. Use the unchanged, unbranded Apache license from the same build.
$cfg = $packages | Where-Object name -eq 'cfg-if' | Select-Object -First 1
$apacheFile = Join-Path (Split-Path -Parent $cfg.manifest_path) 'LICENSE-APACHE'
$apache = [IO.File]::ReadAllText($apacheFile, $utf8)
if (-not $apache.Contains('Copyright [yyyy] [name of copyright owner]') -or
    -not $apache.Contains('END OF TERMS AND CONDITIONS')) {
    throw 'Review the cached Apache License 2.0 before packaging.'
}

[void]$index.AppendLine("Sideview  |  Rust dependencies for $platform")
[void]$index.AppendLine()
[void]$index.AppendLine("This index covers $($packages.Count) packages, including build tools and macros.")
[void]$index.AppendLine('Each entry lists the license expression from Cargo and any bundled notices.')
[void]$index.AppendLine('Bracketed numbers refer to the texts below. Identical texts appear once.')
[void]$index.AppendLine('Where an archive omits the full Apache 2.0 text, the index includes the')
[void]$index.AppendLine('standard license for packages that offer that option.')

$fallbacks = 0
foreach ($pkg in $packages) {
    if ($pkg.source -ne 'registry+https://github.com/rust-lang/crates.io-index' -or -not $pkg.license) {
        throw "Review the source and license of $($pkg.name) before packaging."
    }
    [void]$index.AppendLine()
    [void]$index.AppendLine("$($pkg.name) $($pkg.version)  |  $($pkg.license)")
    [void]$index.AppendLine("    https://crates.io/crates/$($pkg.name)/$($pkg.version)")
    $folder = Split-Path -Parent $pkg.manifest_path
    # Nested licenses include the bundled third-party code in ring and tracing-core.
    $files = @([IO.Directory]::EnumerateFiles($folder, '*', [IO.SearchOption]::AllDirectories) |
        Where-Object { [IO.Path]::GetFileName($_) -match '^(?:UNLICEN[CS]E|LICEN[CS]E|COPYING|COPYRIGHT|NOTICES?|AUTHORS|PATENTS|THIRD[-_]PARTY)(?:$|[-_.])' } |
        Sort-Object)
    $hasApache = $false
    foreach ($file in $files) {
        $relative = [IO.Path]::GetRelativePath($folder, $file).Replace('\', '/')
        $text = [IO.File]::ReadAllText($file, $utf8)
        Add-NoticeText $relative $text
        if ($text.Contains('END OF TERMS AND CONDITIONS')) { $hasApache = $true }
    }
    if (-not $hasApache -and $pkg.license -match '\bApache-2\.0\b') {
        Add-NoticeText 'Apache License 2.0' $apache
        $fallbacks++
    } elseif (-not $files.Count) {
        throw "Missing license for $($pkg.name) $($pkg.version)."
    }
}

[void]$index.AppendLine()
[void]$index.AppendLine('LICENSES AND NOTICES')
for ($i = 0; $i -lt $texts.Count; $i++) {
    [void]$index.AppendLine()
    [void]$index.AppendLine(('[{0:000}] --------------------------------------------------------------' -f ($i + 1)))
    [void]$index.AppendLine($texts[$i])
}
$document = $index.ToString()
if ($document.Contains($project) -or $document -match '(?i)\b[A-Z]:[\\/](Users|Documents and Settings)[\\/]|/home/[^/]+/') {
    throw 'A local path was found in the notices.'
}
$outputDir = Join-Path $project 'target/notices'
[void][IO.Directory]::CreateDirectory($outputDir)
[IO.File]::WriteAllText((Join-Path $outputDir 'Rust-dependencies.txt'), $document, $utf8)
Write-Output "$($packages.Count) crates, $($texts.Count) distinct notices, $fallbacks supplementary Apache licenses."
