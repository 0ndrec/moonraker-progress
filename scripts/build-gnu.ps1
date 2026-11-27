# Runs cargo with the GNU Rust toolchain, for machines without Visual Studio Build Tools.
#
#   .\scripts\build-gnu.ps1                 # cargo build --release
#   .\scripts\build-gnu.ps1 test            # any cargo arguments
#
# The dlltool.exe bundled with rust-mingw needs an assembler (as.exe) that is not shipped, so
# raw-dylib import libraries are made with llvm-dlltool (llvm-ar.exe from llvm-tools, renamed).
# Linking uses rust-lld: the bundled ld mishandles LLVM import libraries (the exe crashes at start).
param([Parameter(ValueFromRemainingArguments = $true)] [string[]] $CargoArgs = @('build', '--release'))
$ErrorActionPreference = 'Stop'

$tc = 'stable-x86_64-pc-windows-gnu'
rustup toolchain install $tc --profile minimal --component rust-mingw,llvm-tools --no-self-update
if ($LASTEXITCODE) { exit $LASTEXITCODE }

$bin = Join-Path (rustc "+$tc" --print sysroot) 'lib\rustlib\x86_64-pc-windows-gnu\bin'
$dlltool = Join-Path $bin 'llvm-dlltool.exe'
if (-not (Test-Path $dlltool)) { Copy-Item (Join-Path $bin 'llvm-ar.exe') $dlltool }

# 0x1F-separated, so paths with spaces are safe
$env:CARGO_ENCODED_RUSTFLAGS = "-Clinker=rust-lld$([char]0x1f)-Clinker-flavor=ld.lld$([char]0x1f)-Cdlltool=$dlltool"
cargo "+$tc" @CargoArgs
exit $LASTEXITCODE
