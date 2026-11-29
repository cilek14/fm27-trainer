# Bridge DLL'ini derleyip bridge/dist/ altına koyar ve kaynak özetini yazar.
# Release'ten önce çalıştırıp bridge/dist'i commit et (docs/RELEASING.md).
#
#   pwsh tools/build-bridge.ps1 -FM27Dir "D:\Steam\steamapps\common\Football Manager 27"
#
# Kaynak özeti (app/src/bridge_install.rs, bridge_source_hash ile aynı kural): bridge/*.cs ve bridge/*.csproj,
# dosya adına göre sıralı; her dosya için "ad\n" + içerik (satır sonları LF) + "\n"; SHA-256, küçük harfli hex.
param(
    [string]$FM27Dir = 'C:\Program Files (x86)\Steam\steamapps\common\Football Manager 27'
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$bridge = Join-Path $root 'bridge'
$dist = Join-Path $bridge 'dist'
$out = Join-Path $bridge 'bin\dist-build'

if (-not (Test-Path (Join-Path $FM27Dir 'BepInEx\core\BepInEx.Unity.IL2CPP.dll'))) {
    throw "BepInEx 6 IL2CPP bulunamadı: $FM27Dir"
}

dotnet build (Join-Path $bridge 'FM27Trainer.Bridge.csproj') -c Release "-p:FM27Dir=$FM27Dir" -o $out
if ($LASTEXITCODE -ne 0) { throw "dotnet build başarısız ($LASTEXITCODE)" }

New-Item -ItemType Directory -Force $dist | Out-Null
Copy-Item (Join-Path $out 'FM27Trainer.Bridge.dll') (Join-Path $dist 'FM27Trainer.Bridge.dll') -Force

$files = @(Get-ChildItem $bridge -File | Where-Object { $_.Extension -in '.cs', '.csproj' } | Sort-Object { $_.Name } -Culture '')
$ms = New-Object System.IO.MemoryStream
$utf8 = New-Object System.Text.UTF8Encoding($false)
foreach ($f in $files) {
    $nameBytes = $utf8.GetBytes($f.Name + "`n")
    $ms.Write($nameBytes, 0, $nameBytes.Length)
    $raw = [System.IO.File]::ReadAllBytes($f.FullName)
    # CRLF → LF (yalnızca \r\n çiftleri)
    $norm = New-Object System.Collections.Generic.List[byte]
    for ($i = 0; $i -lt $raw.Length; $i++) {
        if ($raw[$i] -eq 13 -and $i + 1 -lt $raw.Length -and $raw[$i + 1] -eq 10) { continue }
        $norm.Add($raw[$i])
    }
    $ms.Write($norm.ToArray(), 0, $norm.Count)
    $ms.WriteByte(10)
}
$sha = [System.Security.Cryptography.SHA256]::Create()
$hash = ($sha.ComputeHash($ms.ToArray()) | ForEach-Object { $_.ToString('x2') }) -join ''
[System.IO.File]::WriteAllText((Join-Path $dist 'SOURCE.sha256'), "$hash`n")

$dllHash = (Get-FileHash (Join-Path $dist 'FM27Trainer.Bridge.dll') -Algorithm SHA256).Hash.ToLowerInvariant()
Write-Host "bridge/dist/FM27Trainer.Bridge.dll  sha256 $dllHash"
Write-Host "bridge/dist/SOURCE.sha256           $hash"
