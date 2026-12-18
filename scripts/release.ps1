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
    [string]$Depot = "Ganonduff/ferrisdesk"
)
$ErrorActionPreference = "Stop"
Set-Location (Split-Path $PSScriptRoot -Parent)

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
$tag = "v$version"
Write-Host "Version $version -> $tag"

cargo build --release
$dossier = Join-Path ([IO.Path]::GetTempPath()) "ferrisdesk-release-$version"
Remove-Item $dossier -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory $dossier | Out-Null

Copy-Item target\release\ferrisdesk.exe "$dossier\ferrisdesk.exe"
$somme = (Get-FileHash "$dossier\ferrisdesk.exe" -Algorithm SHA256).Hash.ToLower()
Set-Content "$dossier\ferrisdesk.exe.sha256" "$somme  ferrisdesk.exe" -Encoding ascii
Compress-Archive -Path "$dossier\ferrisdesk.exe" -DestinationPath "$dossier\ferrisdesk-$tag-windows-x64.zip"
Write-Host "SHA-256 de l'exe : $somme"

gh release create $tag `
    "$dossier\ferrisdesk.exe" "$dossier\ferrisdesk.exe.sha256" "$dossier\ferrisdesk-$tag-windows-x64.zip" `
    --repo $Depot --title "Ferrisdesk $version" --notes-file $Notes
Write-Host "Release publiée : https://github.com/$Depot/releases/tag/$tag"
