# Côté hôte : prépare un dossier d'entrée (binaire de test + DLL runtime), lance Windows Sandbox sans réseau,
# attend la fin et affiche le résultat. Le Sandbox est jetable : rien ne persiste dans le PC.
param([Parameter(Mandatory)][string]$TestExe, [string]$Work = 'D:\VMs\sandbox-test')
$in = Join-Path $Work 'in'; $out = Join-Path $Work 'out'
Remove-Item $Work -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $in, $out | Out-Null
Copy-Item $TestExe $in
foreach ($d in 'vcruntime140.dll', 'vcruntime140_1.dll', 'msvcp140.dll') { Copy-Item "$env:SystemRoot\System32\$d" $in -ErrorAction SilentlyContinue }
Copy-Item (Join-Path $PSScriptRoot 'guest-run.ps1') $in
$wsb = Join-Path $Work 'test.wsb'
@"
<Configuration>
  <VGpu>Disable</VGpu>
  <Networking>Disable</Networking>
  <MemoryInMB>3072</MemoryInMB>
  <MappedFolders>
    <MappedFolder><HostFolder>$in</HostFolder><SandboxFolder>C:\in</SandboxFolder><ReadOnly>true</ReadOnly></MappedFolder>
    <MappedFolder><HostFolder>$out</HostFolder><SandboxFolder>C:\out</SandboxFolder><ReadOnly>false</ReadOnly></MappedFolder>
  </MappedFolders>
  <LogonCommand><Command>powershell -ExecutionPolicy Bypass -File C:\in\guest-run.ps1</Command></LogonCommand>
</Configuration>
"@ | Set-Content $wsb -Encoding utf8
Start-Process WindowsSandbox.exe -ArgumentList $wsb
$t = Get-Date
while (-not (Test-Path (Join-Path $out 'done.flag')) -and ((Get-Date) - $t).TotalMinutes -lt 20) { Start-Sleep 5 }
Get-Content (Join-Path $out 'result.txt') -ErrorAction SilentlyContinue
