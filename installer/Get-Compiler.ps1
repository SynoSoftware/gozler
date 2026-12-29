#Requires -Version 7
# Installs Inno Setup on a GitHub runner and returns the path of its ISCC.exe.
# Setup.iss needs Inno Setup 7.1, so this installs that exact version instead of
# relying on whatever the runner image carries. The pinned hash is the release
# asset signed by Pyrsys B.V., the Inno Setup publisher, so a replaced download
# fails here.
$ErrorActionPreference = 'Stop'

$installer = Join-Path $env:RUNNER_TEMP 'innosetup-7.1.0-x64.exe'
Invoke-WebRequest -OutFile $installer `
    https://github.com/jrsoftware/issrc/releases/download/is-7_1_0/innosetup-7.1.0-x64.exe
if ((Get-FileHash $installer -Algorithm SHA256).Hash -ne '0362A383ED217D4C4239B5933866DD96D3EB2102737DA92F80F6057A4B40DF2F') {
    throw 'The Inno Setup download does not match the pinned SHA-256.'
}
$dir = Join-Path $env:RUNNER_TEMP 'inno'
$setup = Start-Process -FilePath $installer -Wait -PassThru -ArgumentList `
    "/CURRENTUSER /PORTABLE=1 /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /NOICONS /DIR=`"$dir`""
if ($setup.ExitCode -ne 0) { throw "Inno Setup did not install (exit $($setup.ExitCode))." }
Join-Path $dir 'ISCC.exe'
