#Requires -Version 7
# Runs the Windows half of CI's test job, cheapest check first. The full run
# goes on after a failing step, so one run reports every error; it then exits
# with the first failure's code. Cargo runs at below-normal priority, which every
# rustc and linker process inherits, so a build does not slow interactive work
# on the machine. Warnings are denied through clippy and RUSTDOCFLAGS, not
# RUSTFLAGS, because a RUSTFLAGS change rebuilds every dependency and drops the
# static CRT link set in .cargo/config.toml.
# Every mode builds with --workspace, because a narrower -p resolves dependency
# features differently and rebuilds much of the dependency graph.
param(
    # Runs only the tests whose names contain this filter, to recheck a fix.
    [string] $Test,
    # Runs only the criterion benchmarks whose names match this filter, such as
    # query_2M. --bench '*' selects the bench targets alone; plain cargo bench
    # would also build every library as a bench target.
    [string] $Bench,
    # Runs an ignored synthetic timing test in an optimized build.
    [string] $Timing,
    # Builds the release executables, which the probe measures, because the
    # memory budget is measured on what ships.
    [switch] $Release,
    # With -Release, adds the window's pseudo-language qps-ploc, which the
    # probe's screenshots use to show where a longer translation clips.
    [switch] $Pseudo
)

$ErrorActionPreference = 'Stop'

function Invoke-Cargo {
    Write-Host "cargo $args"
    & cargo @args
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

$failures = [System.Collections.Generic.List[string]]::new()
$exitCode = 0

# Runs one step of the full run and records a failure instead of stopping. A
# compile error then shows again in each later step; that costs seconds, while
# stopping hid every test result behind one formatting or lint error.
function Invoke-CargoStep {
    Write-Host "cargo $args"
    & cargo @args
    if ($LASTEXITCODE -ne 0) {
        $script:failures.Add("cargo $args")
        if ($script:exitCode -eq 0) { $script:exitCode = $LASTEXITCODE }
    }
}

$process = Get-Process -Id $PID
$priority = $process.PriorityClass
$rustdocFlags = $env:RUSTDOCFLAGS
$rustFlags = $env:RUSTFLAGS
Push-Location $PSScriptRoot
try {
    $process.PriorityClass = 'BelowNormal'
    # A new toolchain rebuilds every artifact under new file names and cargo
    # never deletes the old ones, so each update would leave a full stale build
    # behind. Cleaning first costs nothing, because everything rebuilds anyway.
    $targetDir = $env:CARGO_TARGET_DIR ?? (Join-Path $PSScriptRoot 'target')
    $toolchainFile = Join-Path $targetDir 'toolchain.txt'
    $toolchain = (& rustc -vV) -join "`n"
    if ((Test-Path $toolchainFile) -and (Get-Content $toolchainFile -Raw) -ne $toolchain) {
        Invoke-Cargo clean
    }
    New-Item -ItemType Directory -Force $targetDir | Out-Null
    Set-Content $toolchainFile $toolchain -NoNewline
    if ($Timing) {
        Invoke-Cargo test --release --workspace --no-run $Timing
        $process.PriorityClass = $priority
        Invoke-Cargo test --release --workspace --no-fail-fast $Timing '--' --ignored --nocapture --test-threads=1
    }
    elseif ($Test) {
        Invoke-Cargo test --workspace --no-fail-fast $Test
    }
    elseif ($Release) {
        $features = if ($Pseudo) { @('--features', 'gozler-ui/pseudo-language') } else { @() }
        # RUSTFLAGS would replace the static CRT flag in .cargo/config.toml, and
        # the installed service would then need vcruntime140.dll.
        $env:RUSTFLAGS = $null
        Invoke-Cargo build --release --workspace @features
    }
    elseif ($Bench) {
        # The same source measures the same every time, so its medians are
        # kept in benches/results.csv and a source the file holds for this
        # filter is not run again. The source is a hash of the measured files
        # as committed and of their uncommitted changes, so neither a commit
        # of other files nor an iteration left uncommitted runs it again.
        $results = Join-Path $PSScriptRoot 'crates/gozler-core/benches/results.csv'
        # A crate's tests folder and this file build into no bench.
        $measured = 'crates/gozler-core', 'crates/gozler-fileops', 'crates/gozler-client',
            'crates/gozler-winfs', 'Cargo.toml', 'Cargo.lock', '.cargo',
            ':(exclude)crates/gozler-core/benches/results.csv', ':(exclude,glob)crates/*/tests/**'
        $changes = @(& git diff HEAD -- @measured) + @(
            & git ls-files --others --exclude-standard -- @measured |
                ForEach-Object { "$_ $(& git hash-object $_)" })
        $committed = & git ls-tree -r HEAD -- @($measured | Where-Object { $_ -notlike ':*' }) |
            Where-Object { $_ -notmatch 'benches/results\.csv$|^\S+ \S+ \S+\tcrates/[^/]+/tests/' }
        $source = ((@($committed) + $changes) -join "`n" | & git hash-object --stdin).Substring(0, 12)
        $commit = (& git rev-parse --short=12 HEAD) + $(if ($changes) { '+' })
        $recorded = @(Import-Csv $results | Where-Object { $_.source -eq $source -and $_.bench -match $Bench })
        if ($recorded) {
            Write-Host "Recorded for $source, not run again:"
            $recorded | Format-Table commit, date, bench, median_cycles -AutoSize | Out-Host
            return
        }
        Invoke-Cargo bench --workspace --bench '*' --no-run
        # Measured at the caller's priority: below normal, any other load on
        # the machine would take the CPU first and decide the timings.
        $process.PriorityClass = $priority
        $started = Get-Date
        Invoke-Cargo bench --workspace --bench '*' $Bench
        $criterion = $env:CRITERION_HOME ?? (Join-Path $targetDir 'criterion')
        $date = Get-Date -Format 'yyyy-MM-dd'
        Get-ChildItem $criterion -Recurse -Filter estimates.json |
            Where-Object { $_.Directory.Name -eq 'new' -and $_.LastWriteTime -ge $started } |
            ForEach-Object {
                $bench = [IO.Path]::GetRelativePath($criterion, $_.Directory.Parent.FullName) -replace '\\', '/'
                $median = (Get-Content $_.FullName -Raw | ConvertFrom-Json).median.point_estimate
                [pscustomobject]@{
                    source = $source; commit = $commit; date = $date; bench = $bench
                    median_cycles = [long]$median
                }
            } |
            Export-Csv $results -Append -UseQuotes AsNeeded
    }
    else {
        Invoke-CargoStep fmt --all --check
        # A bare -- never reaches a PowerShell function, so it is quoted.
        Invoke-CargoStep clippy --workspace --all-targets '--' -D warnings
        # --no-fail-fast runs every test binary, so one run reports every
        # failing test instead of only the first failing binary's.
        Invoke-CargoStep test --workspace --no-fail-fast
        # Set only for the doc step, as CI does, so doctests run as in CI.
        $env:RUSTDOCFLAGS = '-D warnings'
        Invoke-CargoStep doc --workspace --no-deps --document-private-items
        if ($failures.Count -gt 0) {
            Write-Host "Failed steps:"
            $failures | ForEach-Object { Write-Host "  $_" }
            exit $exitCode
        }
    }
}
finally {
    # Restored because a caller in the same session keeps this process.
    $process.PriorityClass = $priority
    $env:RUSTDOCFLAGS = $rustdocFlags
    $env:RUSTFLAGS = $rustFlags
    Pop-Location
}
