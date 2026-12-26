#Requires -Version 7
# Checks the code without running it, cheapest check first; with -AllTests it
# is the Windows half of CI's test job. The full run goes on after a failing
# step, so one run reports every error, unless the code does not compile; it
# then exits with the first failure's code. Cargo runs at below-normal
# priority, which every rustc and linker process inherits, so a build does not
# slow interactive work on the machine. Warnings are denied in the clippy step
# and through RUSTDOCFLAGS, not RUSTFLAGS, because a RUSTFLAGS change rebuilds
# every dependency and drops the static CRT link set in .cargo/config.toml.
# Every mode builds with --workspace, because a narrower -p resolves dependency
# features differently and rebuilds much of the dependency graph.
param(
    # Adds every test to the full run. They are left out otherwise, because
    # they take most of its time and write files to the disk.
    [switch] $AllTests,
    # Runs only the tests whose names contain this filter, to recheck a fix.
    [string] $Test,
    # Leaves gozler-ui, most of the compile time, out of a full run or -Test.
    # The other crates keep their dependency features, so nothing else
    # rebuilds. A change below the window can still break it, so the last run
    # includes it.
    [switch] $NoWindow,
    # Runs only the criterion benchmarks whose names match this filter, such as
    # query_2M. --bench '*' selects the bench targets alone; plain cargo bench
    # would also build every library as a bench target.
    [string] $Bench,
    # With -Bench, compares the benches of this commit with the working
    # tree's, such as -Against HEAD for the uncommitted changes. Compares
    # criterion benches only, not ssd_copy, and records nothing in
    # benches/results.csv.
    [string] $Against,
    # Runs the ignored synthetic timing tests whose names contain this filter,
    # in an optimized build. A filter that is the name of a file in a crate's
    # tests folder, such as fake_drives, compiles only that file's program.
    [string] $Timing,
    # Builds the release executables, which the probe measures, because the
    # memory budget is measured on what ships.
    [switch] $Release,
    # With -Release, builds only this program, because most of a full release
    # build is the window, which a change to the command line can leave out.
    [ValidateSet('gozler', 'gozlerd', 'gozler-ui')]
    [string] $Only,
    # With -Release, adds the window's pseudo-language qps-ploc, which the
    # probe's screenshots use to show where a longer translation clips.
    [switch] $Pseudo
)

$ErrorActionPreference = 'Stop'
if ($Against -and -not $Bench) {
    throw '-Against needs -Bench, the filter of the benches to compare'
}
if ($Only -and -not $Release) { throw '-Only needs -Release' }
if ($NoWindow -and ($Bench -or $Timing -or $Release)) {
    throw '-NoWindow works only with the full run and -Test'
}
if ($AllTests -and ($Test -or $Bench -or $Timing -or $Release)) {
    throw '-AllTests works only with the full run'
}
$exclude = @(if ($NoWindow) { '--exclude', 'gozler-ui' })

function Invoke-Cargo {
    Write-Host "cargo $args"
    & cargo @args
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

$failures = [System.Collections.Generic.List[string]]::new()
$exitCode = 0

# Runs one step of the full run and records a failure instead of stopping,
# because stopping hid every test result behind one formatting or lint error.
function Invoke-CargoStep {
    Write-Host "cargo $args"
    & cargo @args
    if ($LASTEXITCODE -ne 0) {
        $script:failures.Add("cargo $args")
        if ($script:exitCode -eq 0) { $script:exitCode = $LASTEXITCODE }
    }
}

# Runs the clippy step and sets $compiles to whether the code compiles. Only
# cargo's JSON tells a compile error from a denied lint: the error has an E
# code, or none for a syntax error, and a place in the source, which rustc's
# closing "aborting due to" lacks.
function Invoke-ClippyStep {
    $script:compiles = $true
    # Not -D warnings, because a crate with a denied lint does not compile,
    # which hides the errors of the crates that use it.
    $env:CARGO_BUILD_WARNINGS = 'deny'
    Invoke-CargoStep clippy --workspace @exclude --all-targets --keep-going --message-format=json |
        ForEach-Object { $_ | ConvertFrom-Json } |
        Where-Object reason -eq 'compiler-message' |
        ForEach-Object {
            $message = $_.message
            Write-Host $message.rendered
            if ($message.level -eq 'error' -and $message.spans -and
                (-not $message.code -or $message.code.code -match '^E\d')) {
                $script:compiles = $false
            }
        }
    # A warning would otherwise keep the tests from running.
    $env:CARGO_BUILD_WARNINGS = $buildWarnings
}

# Builds the bench executables of the workspace at $root into $target, and
# gives the name and path of each and the folder of its package, where cargo
# runs it.
function Get-BenchExecutables([string] $root, [string] $target) {
    Push-Location $root
    $env:CARGO_TARGET_DIR = $target
    try {
        Write-Host "cargo bench --workspace --bench * --no-run, in $root"
        $messages = & cargo bench --workspace --bench '*' --no-run --message-format=json-render-diagnostics
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        $messages | ForEach-Object { $_ | ConvertFrom-Json } |
            Where-Object { $_.reason -eq 'compiler-artifact' -and $_.executable } |
            ForEach-Object {
                [pscustomobject]@{
                    name = $_.target.name
                    path = $_.executable
                    folder = Split-Path $_.manifest_path
                }
            }
    }
    finally {
        $env:CARGO_TARGET_DIR = $cargoTargetDir
        Pop-Location
    }
}

# The folder that criterion 0.5 keeps a case's results in, which results.csv
# names the case by: the group and the function, each made safe for a file
# name as `make_filename_safe` does, in lowercase on Windows. A name this
# misses only measures its case again.
function ConvertTo-BenchFolder([string] $id) {
    ($id -split '/', 2 | ForEach-Object { ($_ -replace '[?"/\\*<>:|^]', '_').TrimEnd().ToLowerInvariant() }) -join '/'
}

$process = Get-Process -Id $PID
$priority = $process.PriorityClass
$rustdocFlags = $env:RUSTDOCFLAGS
$rustFlags = $env:RUSTFLAGS
$buildWarnings = $env:CARGO_BUILD_WARNINGS
$cargoTargetDir = $env:CARGO_TARGET_DIR
$criterionHome = $env:CRITERION_HOME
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
        # The optimized tests of every crate take far longer to compile than
        # one test file's program, which needs only the crates it uses.
        $files = (Get-ChildItem crates/*/tests/*.rs).BaseName
        $program = @(if ($files -contains $Timing) { '--test', $Timing })
        Invoke-Cargo test --release --workspace @program --no-run $Timing
        $process.PriorityClass = $priority
        Invoke-Cargo test --release --workspace @program --no-fail-fast $Timing '--' --ignored --nocapture --test-threads=1
    }
    elseif ($Test) {
        Invoke-Cargo test --workspace @exclude --no-fail-fast $Test
    }
    elseif ($Release) {
        $features = if ($Pseudo) { @('--features', 'gozler-ui/pseudo-language') } else { @() }
        # RUSTFLAGS would replace the static CRT flag in .cargo/config.toml, and
        # the installed service would then need vcruntime140.dll.
        $env:RUSTFLAGS = $null
        $program = if ($Only) { @('--bin', $Only) } else { @() }
        Invoke-Cargo build --release --workspace @program @features
    }
    elseif ($Against) {
        # One source measures up to twice as slow in one run as in another,
        # because the clock speed and the other work on this machine change,
        # so a new run against an older row of results.csv cannot show a
        # regression. Both sides here run in turn in one session instead, and
        # a difference counts only when every run of one side lies beyond
        # every run of the other.
        $commit = & git rev-parse --verify --quiet "$Against^{commit}"
        if (-not $commit) { throw "-Against $Against names no commit" }
        $compare = Join-Path $targetDir 'compare'
        # The copy of the commit stays, so the next comparison against the
        # same commit builds nothing on its side.
        $tree = Join-Path $compare 'tree'
        $treeCommit = Join-Path $tree '.commit'
        if (-not (Test-Path $treeCommit) -or (Get-Content $treeCommit -Raw) -ne $commit) {
            Remove-Item $tree -Recurse -Force -ErrorAction Ignore
            New-Item -ItemType Directory -Force $tree | Out-Null
            $archive = Join-Path $compare 'tree.tar'
            & git archive -o $archive $commit
            # -m dates the files now: with the commit's time, which git
            # archive stamps, an older commit looks unchanged to cargo after
            # a newer one was built, and its bench would not build.
            & "$env:SystemRoot\System32\tar.exe" -m -xf $archive -C $tree
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
            Remove-Item $archive
            Set-Content $treeCommit $commit -NoNewline
        }
        # The copy builds in a target folder of its own: built in the main
        # one, its crates take the working tree's file names, and cargo then
        # links the copy's crates into the working tree's next build.
        # ssd_copy never runs here: it is no criterion bench, and a filter
        # that names it would repeat its gigabytes of copies in every run.
        $sides = @{
            new = @(Get-BenchExecutables $PSScriptRoot $targetDir |
                    Where-Object name -ne 'ssd_copy')
            base = @(Get-BenchExecutables $tree (Join-Path $compare 'target') |
                    Where-Object name -ne 'ssd_copy')
        }
        # Copies, so a build that another session starts meanwhile can still
        # replace the executables it owns.
        foreach ($side in 'new', 'base') {
            $bin = Join-Path $compare "bin/$side"
            Remove-Item $bin -Recurse -Force -ErrorAction Ignore
            New-Item -ItemType Directory -Force $bin | Out-Null
            $sides[$side] = $sides[$side] | ForEach-Object {
                Copy-Item $_.path $bin
                [pscustomobject]@{ path = Join-Path $bin (Split-Path $_.path -Leaf); folder = $_.folder }
            }
        }
        $process.PriorityClass = $priority
        $started = Get-Date
        # 6 runs a side: two sides of the same speed lie fully apart by chance
        # in 2 of the 924 orders of 12 runs, 0.2%. An even count lets each
        # side go first equally often, because the first side of a run
        # measured up to 1.5 times slower than the second.
        $runs = 6
        $medians = @{}
        $criterion = Join-Path $compare 'criterion'
        Remove-Item $criterion -Recurse -Force -ErrorAction Ignore
        foreach ($run in 1..$runs) {
            # Each side goes first in every other run, so a machine that slows
            # down or speeds up during the comparison favours neither.
            $order = if ($run % 2) { 'new', 'base' } else { 'base', 'new' }
            foreach ($side in $order) {
                # A folder for each run, so criterion compares no run with
                # another and each run's estimates stand alone.
                $env:CRITERION_HOME = Join-Path $criterion "$side/$run"
                foreach ($executable in $sides[$side]) {
                    Push-Location $executable.folder
                    & $executable.path --bench $Bench
                    $code = $LASTEXITCODE
                    Pop-Location
                    if ($code -ne 0) { exit $code }
                }
                Get-ChildItem $env:CRITERION_HOME -Recurse -Filter estimates.json -ErrorAction Ignore |
                    Where-Object { $_.Directory.Name -eq 'new' } |
                    ForEach-Object {
                        # Not $bench: PowerShell names ignore case, and
                        # that would replace the filter $Bench.
                        $case = [IO.Path]::GetRelativePath($env:CRITERION_HOME, $_.Directory.Parent.FullName) -replace '\\', '/'
                        $key = "$side|$case"
                        if (-not $medians.ContainsKey($key)) {
                            $medians[$key] = [System.Collections.Generic.List[double]]::new()
                        }
                        $medians[$key].Add((Get-Content $_.FullName -Raw | ConvertFrom-Json).median.point_estimate)
                    }
            }
        }
        $middle = { param($values) ($values | Sort-Object)[[math]::Floor($values.Count / 2)] }
        $cycles = { param($values) '{0:N1}M..{1:N1}M' -f (($values | Measure-Object -Minimum).Minimum / 1e6), (($values | Measure-Object -Maximum).Maximum / 1e6) }
        $medians.Keys | ForEach-Object { ($_ -split '\|', 2)[1] } | Sort-Object -Unique | ForEach-Object {
            $base = $medians["base|$_"]
            $new = $medians["new|$_"]
            # Every row has every column, because the table takes its columns
            # from the first row.
            $row = [ordered]@{
                bench = $_
                $Against = if ($base) { & $cycles $base } else { 'none' }
                'working tree' = if ($new) { & $cycles $new } else { 'none' }
                'new / old' = ''
                verdict = 'on one side only'
            }
            if ($base -and $new) {
                $newMax = ($new | Measure-Object -Maximum).Maximum
                $newMin = ($new | Measure-Object -Minimum).Minimum
                $baseMax = ($base | Measure-Object -Maximum).Maximum
                $baseMin = ($base | Measure-Object -Minimum).Minimum
                $row['new / old'] = '{0:N2}' -f ((& $middle $new) / (& $middle $base))
                $row.verdict = if ($newMax -lt $baseMin) { 'faster' } elseif ($newMin -gt $baseMax) { 'slower' } else { 'mixed' }
            }
            [pscustomobject]$row
        } | Format-Table -AutoSize | Out-Host
        $seconds = [int]((Get-Date) - $started).TotalSeconds
        if ($medians.Count) {
            Write-Host "Compared $runs runs a side, in cycles of the bench thread, in $seconds s."
        }
        else {
            Write-Host "No criterion case matches $Bench, so nothing was compared, after $seconds s."
        }
    }
    elseif ($Bench) {
        # Each source's medians are kept in benches/results.csv, which shows
        # where the time goes, and a source the file holds for this
        # filter is not run again. The source is a hash of the compiler's
        # version, the measured files as committed and their uncommitted
        # changes, so neither a commit of other files nor an iteration left
        # uncommitted runs it again, and a new compiler measures it anew.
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
        $source = ((@($toolchain) + @($committed) + $changes) -join "`n" | & git hash-object --stdin).Substring(0, 12)
        $commit = (& git rev-parse --short=12 HEAD) + $(if ($changes) { '+' })
        # The source is not run again only when every case that the filter
        # selects is recorded, so a case that an earlier, narrower filter left
        # out is still measured.
        $selected = @(foreach ($executable in Get-BenchExecutables $PSScriptRoot $targetDir) {
                Push-Location $executable.folder
                & $executable.path --bench --list $Bench | ForEach-Object {
                    if ($_ -match '^(.+): benchmark$') { ConvertTo-BenchFolder $Matches[1] }
                }
                $code = $LASTEXITCODE
                Pop-Location
                # A list that fails part way names too few cases, and the
                # recorded ones would then pass for all of them.
                if ($code -ne 0) { exit $code }
            })
        $recorded = @(Import-Csv $results | Where-Object { $_.source -eq $source -and $_.bench -in $selected })
        if ($selected -and -not ($selected | Where-Object { $_ -notin $recorded.bench })) {
            Write-Host "Recorded for $source, not run again:"
            $recorded | Format-Table commit, date, bench, median_cycles -AutoSize | Out-Host
            return
        }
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
        Invoke-ClippyStep
        if ($compiles) {
            if ($AllTests) {
                # --no-fail-fast runs every test binary, so one run reports
                # every failing test instead of only the first failing binary's.
                Invoke-CargoStep test --workspace @exclude --no-fail-fast
            }
            # Set only for the doc step, as CI does, so doctests run as in CI.
            $env:RUSTDOCFLAGS = '-D warnings'
            Invoke-CargoStep doc --workspace @exclude --no-deps --document-private-items
        }
        else {
            # No test can run then, and the test step would still compile for
            # minutes before it reports the same error.
            Write-Host 'The code does not compile, so the later steps were not run.'
        }
        if (-not $AllTests) { Write-Host 'No test ran; add -AllTests to run them.' }
        if ($NoWindow) { Write-Host 'gozler-ui was left out; the last run must include it.' }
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
    $env:CARGO_BUILD_WARNINGS = $buildWarnings
    $env:CARGO_TARGET_DIR = $cargoTargetDir
    $env:CRITERION_HOME = $criterionHome
    Pop-Location
}
