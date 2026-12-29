#Requires -Version 7.4
# Has GitHub compile and test the working tree with the CI workflow, so this
# machine does neither. The working tree goes to the branch `work` as one commit
# on top of origin/main, and the branch is deleted when the check ends. No
# commit, stage or checkout happens here: `main`, the index and the files stay
# as they are. The repository is public, and so is everything this pushes.
param(
    # Untracked files to send too, such as a new module. The others are listed
    # and stay here, so no private file becomes public unnoticed.
    [string[]] $Add = @(),
    # Has GitHub also build an installer to try and the programs of the drive
    # timing tests, and puts them in target\programs\<run>.
    [switch] $Programs,
    # Makes the commit and shows what it holds, but pushes nothing.
    [switch] $DryRun
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$repo = 'SynoSoftware/gozler'
$indexFile = $env:GIT_INDEX_FILE
$index = Join-Path ([IO.Path]::GetTempPath()) "gozler-check-$PID.index"
$pushed = $false
Push-Location $PSScriptRoot
try {
    # A copy, because staging in the real index would mix with what the owner
    # or another session has staged there.
    Copy-Item (git rev-parse --git-path index) $index
    $env:GIT_INDEX_FILE = $index
    git add --update
    if ($Add) { git add '--' @Add }
    $left = git ls-files --others --exclude-standard
    if ($left) { Write-Host "Untracked files that are not sent:`n  $($left -join "`n  ")" }
    $tree = git write-tree
    $commit = git commit-tree $tree -p origin/main -m 'check: the working tree'
    Write-Host "Commit $commit, beside origin/main: $(git diff --shortstat origin/main $commit)"
    if ($DryRun) { return }

    git push --force origin "${commit}:refs/heads/work"
    $pushed = $true
    $inputs = @(if ($Programs) { '-f', 'programs=true' })
    gh workflow run ci.yml --repo $repo --ref work @inputs
    # GitHub lists a started run only after a moment.
    $run = foreach ($try in 1..20) {
        Start-Sleep -Seconds 3
        $id = gh run list --repo $repo --workflow ci.yml --commit $commit --json databaseId --jq '.[0].databaseId'
        if ($id) { $id; break }
    }
    if (-not $run) { throw "GitHub shows no run of $commit. Another check may have replaced the branch work." }
    Write-Host "https://github.com/$repo/actions/runs/$run"
    gh run watch $run --repo $repo --interval 15 | Out-Null
    gh run view $run --repo $repo
    if ((gh run view $run --repo $repo --json conclusion --jq .conclusion) -ne 'success') {
        # Without the colors, whose escape character gh prints as ^[, the times
        # and the lines of what went well, which are nearly all of the log.
        gh run view $run --repo $repo --log-failed |
            ForEach-Object { $_ -replace '(\x1b|\^\[)\[[0-9;]*m' -replace '\t\S*\d{4}-\d\d-\d\dT[\d:.]+Z ', "`t" } |
            Where-Object { $_ -notmatch '\.\.\. (ok|ignored.*)$|\t +(Compiling|Checking|Downloading|Downloaded|Documenting) ' }
        exit 1
    }
    if ($Programs) {
        $folder = Join-Path $PSScriptRoot "target\programs\$run"
        gh run download $run --repo $repo --name programs --dir $folder
        Write-Host "The programs are in $folder"
    }
}
finally {
    # Restored because a caller in the same session keeps this process.
    $env:GIT_INDEX_FILE = $indexFile
    Remove-Item $index -ErrorAction Ignore
    if ($pushed) {
        # The lease keeps the branch when another check has replaced it. A
        # branch that stays must not hide the result of the check.
        $PSNativeCommandUseErrorActionPreference = $false
        git push "--force-with-lease=work:$commit" origin ':refs/heads/work'
    }
    Pop-Location
}
