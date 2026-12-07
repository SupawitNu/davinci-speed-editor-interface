[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$dist = Join-Path $root 'target/dist'
$null = New-Item -Path $dist -ItemType Directory -Force
Push-Location $root
try {
    $hostTriple = (& rustc -vV | Select-String '^host: ').Line -replace '^host: '
    if ($LASTEXITCODE -ne 0 -or $hostTriple -ne 'x86_64-pc-windows-msvc') {
        throw 'Packaging requires the x64 Windows MSVC Rust toolchain.'
    }
    & cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }

    $metadataJson = & cargo metadata --locked --format-version 1 --filter-platform $hostTriple
    if ($LASTEXITCODE -ne 0) { throw "cargo metadata failed with exit code $LASTEXITCODE" }
    $metadata = ($metadataJson -join "`n") | ConvertFrom-Json
    $target = Join-Path $metadata.target_directory 'release'
    $notices = Join-Path $dist 'THIRD-PARTY-NOTICES.txt'
    $writer = [IO.StreamWriter]::new($notices)
    try {
        $writer.WriteLine('VB-CABLE by VB-Audio is donationware. Users may support the author or buy a license.')
        $writer.WriteLine('https://vb-audio.com/Cable/ | https://vb-audio.com/Services/licensing.htm')
        $writer.WriteLine('Download and install VB-CABLE separately from the vendor.')
        $writer.WriteLine('The Speed Editor handshake is based on bmd.py, Copyright (C) 2021 Sylvain Munaut, under Apache-2.0.')
        $writer.WriteLine('https://github.com/smunaut/blackmagic-misc/blob/master/bmd.py')
        $writer.WriteLine('See LICENSE-APACHE-2.0 in this archive.')
        $writer.WriteLine('Rust dependencies and their corresponding upstream sources follow.')

        $resolved = [Collections.Generic.HashSet[string]]::new([string[]]$metadata.resolve.nodes.id)
        foreach ($dependency in ($metadata.packages | Sort-Object name, version)) {
            if (!$dependency.source -or !$resolved.Contains($dependency.id)) { continue }
            $writer.WriteLine()
            $writer.WriteLine("=== $($dependency.name) $($dependency.version) ($($dependency.license)) ===")
            if ($dependency.source.StartsWith('registry+')) {
                $writer.WriteLine("https://crates.io/crates/$($dependency.name)/$($dependency.version)")
            } else {
                $writer.WriteLine($dependency.source)
            }
            $directory = Split-Path -Parent $dependency.manifest_path
            $texts = @(Get-ChildItem -LiteralPath $directory -File | Where-Object Name -Match '^(licen[cs]e|copying|notice|authors)([-._]|$)' | Select-Object -ExpandProperty FullName)
            if ($dependency.license_file) {
                $texts += Join-Path $directory $dependency.license_file
            }
            foreach ($license in ($texts | Sort-Object -Unique)) {
                if (Test-Path -LiteralPath $license -PathType Leaf) {
                    $writer.WriteLine()
                    $writer.WriteLine([IO.File]::ReadAllText($license))
                }
            }
        }
    } finally {
        $writer.Dispose()
    }

    $package = $metadata.packages | Where-Object id -EQ $metadata.resolve.root
    $bundle = Join-Path $dist "SpeedEditorBridge-$($package.version)-windows-x64.zip"
    $files = @(
        (Join-Path $target 'speed-editor-gui.exe'),
        (Join-Path $target 'speed-editor-bridge.exe'),
        (Join-Path $root 'README.md'),
        (Join-Path $root 'LICENSE-APACHE-2.0'),
        $notices
    )
    Compress-Archive -LiteralPath $files -DestinationPath $bundle -Force

    $archive = [IO.Compression.ZipFile]::Open($bundle, [IO.Compression.ZipArchiveMode]::Update)
    try {
        $example = 'profiles/filmcraft-shortcuts.json'
        $null = [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, (Join-Path $root $example), $example)
    } finally {
        $archive.Dispose()
    }
    $hash = (Get-FileHash -LiteralPath $bundle).Hash.ToLowerInvariant()
    Set-Content -LiteralPath "$bundle.sha256" -Value "$hash  $(Split-Path -Leaf $bundle)" -Encoding ascii
    Get-Item -LiteralPath $bundle, "$bundle.sha256"
} finally {
    Pop-Location
}
