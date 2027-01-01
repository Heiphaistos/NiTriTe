# Exécuté DANS Windows Sandbox : lance les tests destructifs et écrit le résultat dans C:\out.
$ErrorActionPreference = 'Continue'
New-Item -ItemType Directory -Force C:\out | Out-Null
Copy-Item C:\in\* C:\work -Recurse -Force -ErrorAction SilentlyContinue
if (-not (Test-Path C:\work)) { Copy-Item C:\in C:\work -Recurse -Force }
$exe = Get-ChildItem C:\work -Filter 'nitrite_lib-*.exe' | Select-Object -First 1
"whoami: $(whoami)  OS: $((Get-CimInstance Win32_OperatingSystem).Caption)" | Out-File C:\out\result.txt -Encoding utf8
& $exe.FullName --ignored sandbox --test-threads=1 2>&1 | Out-File C:\out\result.txt -Append -Encoding utf8
"EXIT=$LASTEXITCODE" | Out-File C:\out\result.txt -Append -Encoding utf8
"DONE" | Out-File C:\out\done.flag
Stop-Computer -Force
