<#
.SYNOPSIS
  Construit le paquet MSIX de Ferrisdesk pour le Microsoft Store. N'envoie rien.

.DESCRIPTION
  Le paquet n'est pas signé : le Store le signe lui-même. Le même programme sert aussi à la
  version de GitHub ; il voit tout seul qu'il est dans un paquet (src/magasin.rs).
  Il faut le SDK de Windows (makeappx, makepri) et Python avec Pillow.

.EXAMPLE
  .\scripts\store.ps1
#>
$ErrorActionPreference = "Stop"
Set-Location (Split-Path $PSScriptRoot -Parent)

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
# Le Store refuse une version qui commence par 0, et garde le dernier nombre pour lui.
$n = $version.Split('.')
$paquet = "$([int]$n[0] + 1).$($n[1]).$($n[2]).0"
Write-Host "Ferrisdesk $version -> paquet $paquet"

$sdk = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.*\x64\makeappx.exe" | Sort-Object { [version]$_.Directory.Parent.Name } | Select-Object -Last 1
if (-not $sdk) { throw "Le SDK de Windows est introuvable." }
$sdk = $sdk.DirectoryName

# Les mêmes options que scripts/release.ps1.
$env:RUSTFLAGS = "-C target-feature=+crt-static --remap-path-prefix=$env:USERPROFILE=~ --remap-path-prefix=$((Get-Location).Path)=ferrisdesk"
cargo build --release --locked --target-dir target\publication
if ($LASTEXITCODE -ne 0) { throw "La compilation a échoué." }

$sortie = Join-Path (Get-Location) "target\store"
$d = "$sortie\contenu"
Remove-Item $d -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory $d | Out-Null
Copy-Item target\publication\release\ferrisdesk.exe $d
if ((Get-Item "$d\ferrisdesk.exe").VersionInfo.ProductVersion -ne $version) { throw "assets/ferrisdesk.rc n'est pas à la version $version." }
$m = [IO.File]::ReadAllText((Resolve-Path assets\store\AppxManifest.xml)).Replace("@VERSION@", $paquet)
[IO.File]::WriteAllText("$d\AppxManifest.xml", $m)
python assets\store\make_images.py "$d\Assets"
if ($LASTEXITCODE -ne 0) { throw "Les images n'ont pas pu être faites." }

& "$sdk\makepri.exe" createconfig /cf "$sortie\priconfig.xml" /dq en-US /pv 10.0.0 /o | Out-Null
# (Un seul resources.pri, avec toutes les tailles d'image.)
$c = [xml](Get-Content "$sortie\priconfig.xml")
$p = $c.SelectSingleNode("//packaging"); if ($p) { [void]$p.ParentNode.RemoveChild($p) }
$c.Save("$sortie\priconfig.xml")
& "$sdk\makepri.exe" new /pr $d /cf "$sortie\priconfig.xml" /mn "$d\AppxManifest.xml" /of "$d\resources.pri" /o | Out-Null
if ($LASTEXITCODE -ne 0) { throw "makepri a échoué." }

$msix = "$sortie\ferrisdesk-$version-x64.msix"
& "$sdk\makeappx.exe" pack /d $d /p $msix /o
if ($LASTEXITCODE -ne 0) { throw "makeappx a refusé le paquet." }
Write-Host "Paquet : $msix"
