param([switch]$IncludeExactAccount, [switch]$IncludeTtlExperiment)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$sorobanRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../soroban')).Path
$manifestPath = Join-Path $sorobanRoot 'Cargo.toml'
$targetDir = Join-Path $sorobanRoot 'target'
$wasmDir = Join-Path $targetDir 'wasm32v1-none/release'

function Invoke-LockedWasmBuild {
    param([string]$Manifest, [string[]]$Packages = @())

    $buildArgs = @(
        'build', '--offline', '--locked', '--release', '--lib',
        '--target', 'wasm32v1-none', '--target-dir', $targetDir,
        '--manifest-path', $Manifest
    )
    foreach ($package in $Packages) {
        $buildArgs += @('-p', $package)
    }
    & cargo @buildArgs
    if ($LASTEXITCODE -ne 0) {
        throw "Offline WASM build failed for $Manifest (Cargo exit $LASTEXITCODE)."
    }
}

Invoke-LockedWasmBuild -Manifest $manifestPath

# Give Cargo a separate manifest where the existing verifier and router
# dev-dependencies are normal dependencies so they can be built as WASM.
$buildDir = Join-Path $targetDir ('pilot-wasm-build-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $buildDir | Out-Null
$buildManifest = Join-Path $buildDir 'Cargo.toml'
Copy-Item -LiteralPath (Join-Path $sorobanRoot 'Cargo.lock') -Destination (Join-Path $buildDir 'Cargo.lock')
$utf8 = [System.Text.UTF8Encoding]::new($false)
$manifest = [IO.File]::ReadAllText($manifestPath)
$sharedPath = (Resolve-Path -LiteralPath (Join-Path $sorobanRoot '../shared')).Path.Replace('\', '/')
$verifierPath = (Resolve-Path -LiteralPath (Join-Path $sorobanRoot 'vendor/stellar-risc0-verifier/contracts/groth16-verifier')).Path.Replace('\', '/')
$manifest = $manifest.Replace('"../shared"', '"' + $sharedPath + '"')
$manifest = $manifest.Replace('"vendor/stellar-risc0-verifier/contracts/groth16-verifier"', '"' + $verifierPath + '"')
$compatPath = (Join-Path $sorobanRoot 'vendor/stellar-crypto-compat').Replace('\', '/')
$manifest = $manifest.Replace('"vendor/stellar-crypto-compat/', '"' + $compatPath + '/')
$verifier = [regex]::Match($manifest, '(?m)^groth16-verifier = [^\r\n]+')
$router = [regex]::Match($manifest, '(?m)^risc0-router = [^\r\n]+')
if (!$verifier.Success -or !$router.Success) {
    throw 'Expected existing verifier and router dependencies in the Soroban manifest.'
}
$manifest = $manifest.Replace($verifier.Value, '').Replace($router.Value, '')
$manifest = $manifest.Replace('[dependencies]', "[dependencies]`n$($verifier.Value)`n$($router.Value)")
$libPath = (Join-Path $sorobanRoot 'src/lib.rs').Replace('\', '/')
$chainManifest = $manifest.Replace('[lib]', ('[lib]' + "`n" + 'path = "' + $libPath + '"'))
[IO.File]::WriteAllText($buildManifest, $chainManifest, $utf8)
Invoke-LockedWasmBuild -Manifest $buildManifest -Packages @('groth16-verifier', 'risc0-router')

# Build the test contracts against the attestation contract's compiled ABI.
Copy-Item -LiteralPath (Join-Path $wasmDir 'neurochain_zk_guardrail_soroban.wasm') -Destination $buildDir
$contracts = [ordered]@{ soroban_pilot_transfer_gate = 'transfer_gate.rs' }
if ($IncludeExactAccount -or $IncludeTtlExperiment) {
    $contracts['soroban_exact_test_account'] = 'exact_account_contract.rs'
}
$files = @('neurochain_zk_guardrail_soroban.wasm', 'risc0_router.wasm', 'groth16_verifier.wasm')
foreach ($name in $contracts.Keys) {
    $path = (Join-Path $sorobanRoot ('tests/groth16_proof/' + $contracts[$name])).Replace('\', '/')
    $contractManifest = $manifest.Replace('[lib]', ('[lib]' + "`n" + 'name = "' + $name + '"' + "`n" + 'path = "' + $path + '"'))
    $contractManifest = $contractManifest.Replace('default-features = false }', 'default-features = false, features = ["alloc"] }')
    $contractManifest = $contractManifest.Replace('soroban-sdk = "=25.1.0"', 'soroban-sdk = { version = "=25.1.0", features = ["alloc"] }')
    [IO.File]::WriteAllText($buildManifest, $contractManifest, $utf8)
    Invoke-LockedWasmBuild -Manifest $buildManifest
    $files += "$name.wasm"
}

if ($IncludeTtlExperiment) {
    # Keep the pre-change renewal behavior available as a comparison.
    $source = [IO.File]::ReadAllText($libPath)
    $current = 'env.storage().instance().extend_ttl(max_ttl / 2, max_ttl);'
    if ([regex]::Matches($source, [regex]::Escape($current)).Count -ne 1) {
        throw 'Expected exactly one attestation instance TTL renewal'
    }
    $baselinePath = (Join-Path $buildDir 'attestation_ttl_baseline.rs').Replace('\', '/')
    $baseline = $source.Replace($current, 'env.storage().instance().extend_ttl(max_ttl, max_ttl);')
    [IO.File]::WriteAllText($baselinePath, $baseline, $utf8)
    $baselineManifest = $manifest.Replace('[lib]', ('[lib]' + "`n" + 'name = "neurochain_zk_guardrail_soroban_ttl_baseline"' + "`n" + 'path = "' + $baselinePath + '"'))
    [IO.File]::WriteAllText($buildManifest, $baselineManifest, $utf8)
    Invoke-LockedWasmBuild -Manifest $buildManifest
    $files += 'neurochain_zk_guardrail_soroban_ttl_baseline.wasm'
}

foreach ($file in $files) {
    $hash = (Get-FileHash -LiteralPath (Join-Path $wasmDir $file) -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-Output "$hash  $file"
}
Write-Output "WASM directory: $wasmDir"
