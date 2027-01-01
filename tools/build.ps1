[CmdletBinding()]
param([switch]$Test, [switch]$Small)
$ErrorActionPreference = 'Stop'
Push-Location -LiteralPath (Split-Path -Parent $PSScriptRoot)
$flags = $env:CARGO_ENCODED_RUSTFLAGS
try {
    # Panic messages of libraries hold source paths. Keep the user's folder out of the compiler.
    $cargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    $env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$cargo=cargo"
    cargo build --release --locked
    if ($LASTEXITCODE) { throw 'Larp build failed' }
    Copy-Item -LiteralPath 'target/release/larp.exe' -Destination 'larp.exe'
    if ($Small) {
        cargo build --profile small --locked
        if ($LASTEXITCODE) { throw 'Compact build failed' }
    }
    if ($Test) {
        python tools/host.py --check
        if ($LASTEXITCODE) { throw 'src/ir/host.obj is out of date, run python tools/host.py' }
        cargo test --release --locked
        if ($LASTEXITCODE) { throw 'Compiler tests failed' }
        foreach ($program in Get-ChildItem -Path 'examples/*.larp','bench/*.larp') {
            $result = & .\larp.exe check $program.FullName --json
            if ($LASTEXITCODE) { throw $result }
            if (($result | ConvertFrom-Json).tests.Count -gt 0) {
                Write-Output $program.Name
                & .\larp.exe test $program.FullName
                if ($LASTEXITCODE) { throw "Larp test failed in $($program.Name)" }
            }
        }
    }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $flags
    Pop-Location
}
