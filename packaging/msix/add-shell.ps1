param(
    [Parameter(Mandatory)][string]$Layout,
    [Parameter(Mandatory)][string]$Dll
)

$ErrorActionPreference = 'Stop'
$manifestPath = Join-Path $Layout 'Package.appxmanifest'
[xml]$manifest = Get-Content $manifestPath -Raw
[xml]$fragment = Get-Content "$PSScriptRoot/ShellExtensions.xml" -Raw
$package = $manifest.DocumentElement
$extension = $manifest.ImportNode($fragment.DocumentElement, $true)
foreach ($prefix in 'com', 'desktop4', 'desktop5') {
    $attribute = "xmlns:$prefix"
    $package.SetAttribute($attribute, $extension.GetAttribute($attribute))
    $extension.RemoveAttribute($attribute)
    $package.IgnorableNamespaces += " $prefix"
}
$application = $package.Applications.Application
$null = $application.AppendChild($extension)
Copy-Item -LiteralPath $Dll -Destination (Join-Path $Layout 'gitmun_explorer.dll')
$manifest.Save((Resolve-Path $manifestPath).Path)
