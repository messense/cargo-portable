# Map the runner's licensed Visual Studio and Windows SDK to the xwin layout.
param([string]$Toolset, [string]$Stl, [switch]$Arm64, [switch]$Native)

$ErrorActionPreference = 'Stop'
if ($Native) {
    # Use exactly the toolset and architecture that built the compiler.
    $vc = $env:VCToolsInstallDir
    $arches = switch ($env:VSCMD_ARG_TGT_ARCH) {
        'arm64' { @{ arm64 = 'aarch64' } }
        'x64'   { @{ x64 = 'x86_64' } }
        'amd64' { @{ x64 = 'x86_64' } }
        default { throw "Unsupported developer shell target: $env:VSCMD_ARG_TGT_ARCH" }
    }
} else {
    $vs = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if (!$vs) { throw 'Visual Studio with x86/x64 tools not found' }
    & "$vs\Common7\Tools\Launch-VsDevShell.ps1" -SkipAutomaticLocation -Arch amd64 -HostArch amd64
    $vc = (Get-ChildItem "$vs\VC\Tools\MSVC" -Directory -Filter "$Toolset.*" | Sort-Object Name -Descending | Select-Object -First 1).FullName
    $arches = @{ x86 = 'x86'; x64 = 'x86_64' }
    if ($Arm64) { $arches.arm64 = 'aarch64' }
}
$root = "$env:RUNNER_TEMP\msvc-sdk"
if (!$vc) { throw "MSVC $Toolset toolset not found" }
$kits = $env:WindowsSdkDir
$version = $env:WindowsSDKVersion.TrimEnd('\')
New-Item -ItemType Directory -Path "$root\crt\lib", "$root\sdk\lib\um", "$root\sdk\lib\ucrt"
if ($Stl) {
    # Overlay only the open-source STL, never write through a junction into VS.
    Copy-Item "$vc\include" "$root\crt\include" -Recurse
    Copy-Item "$Stl\*" "$root\crt\include" -Recurse -Force
} else {
    New-Item -ItemType Junction -Path "$root\crt\include" -Target "$vc\include"
}
New-Item -ItemType Junction -Path "$root\sdk\include" -Target "$kits\Include\$version"
foreach ($arch in $arches.Keys) {
    $name = $arches[$arch]
    New-Item -ItemType Junction -Path "$root\crt\lib\$name" -Target "$vc\lib\$arch"
    foreach ($lib in 'um', 'ucrt') {
        New-Item -ItemType Junction -Path "$root\sdk\lib\$lib\$name" -Target "$kits\Lib\$version\$lib\$arch"
    }
}
"CARGO_PORTABLE_MSVC_SDK=$root" >> $env:GITHUB_ENV
if (!$Native) { "LIBCLANG_PATH=$env:ProgramFiles\LLVM\bin" >> $env:GITHUB_ENV }
