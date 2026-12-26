param(
    [ValidateSet('tiny', 'base')] [string] $Voice = 'tiny',
    [ValidateSet('cpu', 'directml', 'cuda')] [string] $Runtime = 'cpu'
)
$ErrorActionPreference = 'Stop'
$dir = Join-Path (Split-Path $PSScriptRoot) 'models'
New-Item -Path $dir -ItemType Directory -Force | Out-Null

function Get-VerifiedFile($Url, $Hash, $Path) {
    if ((Test-Path -LiteralPath $Path) -and (Get-FileHash -LiteralPath $Path).Hash -eq $Hash) { return }
    Write-Host "Downloading $([IO.Path]::GetFileName($Path))"
    curl.exe -fLsS --retry 3 --proto '=https' $Url -o "$Path.part"
    if ($LASTEXITCODE -ne 0 -or (Get-FileHash -LiteralPath "$Path.part").Hash -ne $Hash) {
        throw "Download failed or did not match the expected file at $Url"
    }
    Move-Item -LiteralPath "$Path.part" -Destination $Path -Force
}
foreach ($line in Get-Content (Join-Path $PSScriptRoot 'models.txt')) {
    $sha, $url = $line.Split(' ')
    $name = $url.Split('/')[-1]
    if ($name.EndsWith('.bin') -and $name -ne "ggml-$Voice.en.bin") { continue }
    Get-VerifiedFile $url $sha (Join-Path $dir $name)
}
$lib = Join-Path $dir $Runtime
New-Item -Path $lib -ItemType Directory -Force | Out-Null
function Expand-Runtime($Url, $Sha, $Folder, $Pattern) {
    $file = Join-Path $lib ($Url.Split('/')[-1])
    Get-VerifiedFile $Url $Sha $file
    tar.exe -xf $file -C $lib --strip-components ($Folder.Split('/').Length) "$Folder/$Pattern"
    if ($LASTEXITCODE -ne 0) { throw "Cannot extract $file" }
    Remove-Item -LiteralPath $file
}
$releases = 'https://github.com/microsoft/onnxruntime/releases/download/v1.24.4'
$nuget = 'https://api.nuget.org/v3-flatcontainer'
switch ($Runtime) {
    'cpu' {
        Expand-Runtime "$releases/onnxruntime-win-x64-1.24.4.zip" d2319fddfb6ea4db99ccc4b60c85c517bcd855721f5daa6a06d40d7cb2ee2357 'onnxruntime-win-x64-1.24.4/lib' '*.dll'
    }
    'directml' {
        Expand-Runtime "$nuget/microsoft.ml.onnxruntime.directml/1.24.4/microsoft.ml.onnxruntime.directml.1.24.4.nupkg" 57e9f11b73437bef7a309496135d4c1f96b1a8e9ddba60013fa27bfc1d788681 'runtimes/win-x64/native' '*.dll'
        Expand-Runtime "$nuget/microsoft.ai.directml/1.15.4/microsoft.ai.directml.1.15.4.nupkg" 4e7cb7ddce8cf837a7a75dc029209b520ca0101470fcdf275c1f49736a3615b9 'bin/x64-win' 'DirectML.dll'
    }
    'cuda' {
        Expand-Runtime "$releases/onnxruntime-win-x64-gpu-1.24.4.zip" ef3337a0b8184eb8beec310f7c83bd50376b3eefc43aab84ac8e452f6987df0a 'onnxruntime-win-x64-gpu-1.24.4/lib' '*.dll'
    }
}
Write-Host "Ready in $dir"
