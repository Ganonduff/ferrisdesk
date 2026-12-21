<#
.SYNOPSIS
  Compile Ferrisdesk et publie une release GitHub que la mise à jour intégrée sait installer.

.DESCRIPTION
  La mise à jour automatique (Réglages > À propos) cherche, sur la dernière release, deux
  fichiers joints : `ferrisdesk.exe` et `ferrisdesk.exe.sha256`. Ce script les crée, ajoute
  aussi un zip pour le téléchargement à la main, et appelle `gh release create`.

  Avant de lancer : monter la version dans Cargo.toml et assets/ferrisdesk.rc, committer,
  puis écrire les notes (un fichier Markdown).

.EXAMPLE
  .\scripts\release.ps1 -Notes notes-0.2.0.md
#>
param(
    [Parameter(Mandatory = $true)][string]$Notes,
    [string]$Depot = "Ganonduff/ferrisdesk",
    # Prépare les fichiers sans rien publier.
    [switch]$Essai
)
$ErrorActionPreference = "Stop"
Set-Location (Split-Path $PSScriptRoot -Parent)

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
$tag = "v$version"
Write-Host "Version $version -> $tag"

# Sans ça, le compilateur inscrit les chemins de ce PC (et le nom d'utilisateur) dans l'exe.
# crt-static : l'exe contient le moteur C++ (VCRUNTIME140.dll), absent d'un Windows neuf.
$env:RUSTFLAGS = "-C target-feature=+crt-static --remap-path-prefix=$env:USERPROFILE=~ --remap-path-prefix=$((Get-Location).Path)=ferrisdesk"
# Dossier à part : l'appli en cours d'utilisation n'a pas besoin d'être fermée.
cargo build --release --locked --target-dir target\publication
if ($LASTEXITCODE -ne 0) { throw "La compilation a échoué." }
$exe = "target\publication\release\ferrisdesk.exe"
$contenu = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes((Resolve-Path $exe)))
if ($contenu.Contains("\Users\$env:USERNAME")) { throw "L'exe contient encore un chemin personnel." }
if ($contenu.Contains("VCRUNTIME140")) { throw "L'exe a encore besoin de VCRUNTIME140.dll." }
if ((Get-Item $exe).VersionInfo.ProductVersion -ne $version) { throw "assets/ferrisdesk.rc n'est pas à la version $version." }
$dossier = Join-Path ([IO.Path]::GetTempPath()) "ferrisdesk-release-$version"
Remove-Item $dossier -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory $dossier | Out-Null

Copy-Item $exe "$dossier\ferrisdesk.exe"
$somme = (Get-FileHash "$dossier\ferrisdesk.exe" -Algorithm SHA256).Hash.ToLower()
Set-Content "$dossier\ferrisdesk.exe.sha256" "$somme  ferrisdesk.exe" -Encoding ascii
Compress-Archive -Path "$dossier\ferrisdesk.exe" -DestinationPath "$dossier\ferrisdesk-$tag-windows-x64.zip"
Write-Host "SHA-256 de l'exe : $somme"
if ($Essai) { Write-Host "Essai : rien n'est publié. Fichiers dans $dossier"; return }

gh release create $tag `
    "$dossier\ferrisdesk.exe" "$dossier\ferrisdesk.exe.sha256" "$dossier\ferrisdesk-$tag-windows-x64.zip" `
    --repo $Depot --title "Ferrisdesk $version" --notes-file $Notes
if ($LASTEXITCODE -ne 0) { throw "La publication a échoué." }
Write-Host "Release publiée : https://github.com/$Depot/releases/tag/$tag"
