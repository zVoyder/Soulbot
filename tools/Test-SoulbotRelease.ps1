[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Installer,
    [Parameter(Mandatory)][string]$InstallerSha256,
    [Parameter(Mandatory)][string]$PublisherThumbprint,
    [Parameter(Mandatory)][string]$UpdateManifest,
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$ReleaseHost,
    [string]$Target = 'windows-x86_64'
)

$ErrorActionPreference = 'Stop'
if ($InstallerSha256 -notmatch '^[a-fA-F0-9]{64}$') { throw 'Enter the expected installer SHA-256.' }
$thumbprint = $PublisherThumbprint -replace '\s',''
if ($thumbprint -notmatch '^[a-fA-F0-9]{40}$') { throw 'Enter the approved Authenticode certificate thumbprint.' }
if ($ReleaseHost -notmatch '^[a-zA-Z0-9.-]+$') { throw 'Enter the exact approved release host name.' }

$item = Get-Item -LiteralPath $Installer
if ($item.PSIsContainer -or $item.Extension -notin @('.exe','.msi') -or $item.Length -lt 4096) {
    throw 'The Windows artifact is not a plausible NSIS/MSI installer.'
}
$digest = (Get-FileHash -LiteralPath $item.FullName -Algorithm SHA256).Hash
if ($digest -ine $InstallerSha256) { throw 'Installer SHA-256 differs from the release digest.' }

$signature = Get-AuthenticodeSignature -LiteralPath $item.FullName
if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ine $thumbprint) {
    throw 'The installer lacks a valid signature from the approved Windows publisher.'
}
$manifestItem = Get-Item -LiteralPath $UpdateManifest
if ($manifestItem.PSIsContainer -or $manifestItem.Length -gt 262144) { throw 'Unexpected updater manifest size.' }
$manifest = Get-Content -LiteralPath $manifestItem.FullName -Raw | ConvertFrom-Json
if ($manifest.version -cne $Version) { throw 'The updater manifest version does not match the candidate release.' }
$platform = $manifest.platforms.PSObject.Properties[$Target].Value
if (-not $platform -or [string]::IsNullOrWhiteSpace($platform.signature)) {
    throw 'The Windows platform entry lacks the update signature.'
}
[Uri]$url = $platform.url
if ($url.Scheme -cne 'https' -or $url.Host -ine $ReleaseHost -or $url.UserInfo -or -not $url.IsDefaultPort) {
    throw 'The update URL does not use approved HTTPS distribution.'
}
[pscustomobject]@{
    Installer = $item.Name
    SHA256 = $digest
    Authenticode = 'Valid for approved publisher'
    Manifest = 'Expected version, Windows target, HTTPS host and signature field present'
    StillRequired = 'Cryptographic updater validation, N-to-N+1 smoke test, audio/Discord acceptance and portal download verification.'
}
