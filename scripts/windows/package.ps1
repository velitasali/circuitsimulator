# Bundle circuitsimulator.exe with the Qt libraries it loads.
# Run from anywhere:
#   pwsh scripts/windows/package.ps1
#   pwsh scripts/windows/package.ps1 -Configuration debug
#   pwsh scripts/windows/package.ps1 -BuildInstaller
#   pwsh scripts/windows/package.ps1 -BuildMsix
#   pwsh scripts/windows/package.ps1 -BuildMsix -MsixStore -MsixPackageName "..." -MsixPublisher "CN=..."
#
# The folder is dist/windows. scripts/windows/circuitsimulator.iss packs that
# folder into a setup program using Inno Setup (ISCC.exe).
# scripts/windows/AppxManifest.xml.in + makeappx.exe/makepri.exe pack an MSIX package.

param(
    [ValidateSet("release", "debug")]
    [string]$Configuration = "release",
    [ValidateSet("auto", "x64", "arm64")]
    [string]$Arch = "auto",
    [switch]$BuildInstaller,
    [switch]$BuildMsix,
    [switch]$MsixStore,
    [string]$MsixPackageName = "",
    [string]$MsixPublisher = "",
    [string]$MsixPublisherDisplayName = "",
    [string]$MsixDisplayName = "",
    [string]$MsixVersion = "",
    [string]$CertPath = "",
    [string]$CertPassword = "",
    [string]$CertThumbprint = ""
)

if ($MsixStore) {
    $BuildMsix = $true
}

$ErrorActionPreference = "Stop"
$Root = Resolve-Path (Join-Path $PSScriptRoot "..\..")

$CargoTomlPath = Join-Path $Root "Cargo.toml"
$CargoToml = Get-Content -Raw $CargoTomlPath
if ($CargoToml -match '(?ms)^\[workspace\.package\]\s+.*?^\s*version\s*=\s*"([^"]+)"') {
    $Version = $Matches[1]
} else {
    throw "Could not parse [workspace.package] version from $CargoTomlPath"
}

$ExeName = "circuitsimulator.exe"
$Built = Join-Path $Root "target\$Configuration\$ExeName"
if (-not (Test-Path $Built)) {
    throw "No binary at $Built. Build it with: cargo build -p cs-app $(if ($Configuration -eq 'release') { '--release' })"
}

function Get-PeArchitecture {
    param([Parameter(Mandatory)][string]$BinaryPath)
    $fs = [System.IO.File]::OpenRead($BinaryPath)
    try {
        $br = New-Object System.IO.BinaryReader($fs)
        if ($fs.Length -lt 0x40) { return $null }
        $fs.Seek(0x3C, [System.IO.SeekOrigin]::Begin) | Out-Null
        $peOffset = $br.ReadInt32()
        if ($peOffset -lt 0 -or ($peOffset + 6) -gt $fs.Length) { return $null }
        $fs.Seek($peOffset, [System.IO.SeekOrigin]::Begin) | Out-Null
        $sig = $br.ReadUInt32()
        if ($sig -ne 0x00004550) { return $null } # "PE\0\0"
        $machine = $br.ReadUInt16()
        switch ($machine) {
            0x8664 { return "x64" }
            0xAA64 { return "arm64" }
            default { return $null }
        }
    } finally {
        $fs.Dispose()
    }
}

$DetectedArch = Get-PeArchitecture -BinaryPath $Built
if (-not $DetectedArch) {
    $osArch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
    $DetectedArch = if ($osArch -eq "arm64") { "arm64" } else { "x64" }
}
if ($Arch -eq "auto") {
    $ResolvedArch = $DetectedArch
} else {
    if ($DetectedArch -and $Arch -ne $DetectedArch) {
        throw "Requested -Arch $Arch does not match PE binary architecture ($DetectedArch) at $Built."
    }
    $ResolvedArch = $Arch
}
Write-Host "Packaging Windows ($ResolvedArch) binary: $Built"

$Dest = Join-Path $Root "dist\windows"
if (Test-Path $Dest) {
    Remove-Item -Recurse -Force $Dest
}
New-Item -ItemType Directory -Path $Dest | Out-Null
Copy-Item $Built (Join-Path $Dest $ExeName)

$Qmake = Get-Command qmake -ErrorAction SilentlyContinue
if (-not $Qmake) {
    throw "qmake is not on PATH. Install Qt 6 and add its bin directory before running this script."
}
$QtBin = (& qmake -query QT_INSTALL_BINS).Trim()
$Deploy = Join-Path $QtBin "windeployqt.exe"
if (-not (Test-Path $Deploy)) {
    throw "windeployqt was not next to qmake ($QtBin)."
}

$QmlDir = Join-Path $Root "qml"
& $Deploy --no-opengl-sw --compiler-runtime --qmldir $QmlDir (Join-Path $Dest $ExeName)
if ($LASTEXITCODE -ne 0) {
    throw "windeployqt failed with exit code $LASTEXITCODE"
}

# Remove ancient D3Dcompiler_47.dll and opengl32sw.dll if copied by windeployqt.
# Modern Windows 10/11 includes the DirectX 12 compatible compiler in System32.
# An outdated 2014 D3Dcompiler_47.dll in the app directory breaks wgpu/Vello GPU rendering.
Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $Dest "D3Dcompiler_47.dll")
Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $Dest "opengl32sw.dll")

# The MinGW runtime that linked the exe has to be the one the process loads.
# windeployqt copies it when it can see gcc. Copy the usual trio if gcc is
# on PATH and a name is still missing (MinGW builds only; skip on MSVC builds).
$IsMinGwBuild = (Test-Path (Join-Path $Dest "libstdc++-6.dll")) -or (Test-Path (Join-Path $Dest "libgcc_s_seh-1.dll")) -or (Test-Path (Join-Path $Dest "libwinpthread-1.dll"))
$Gcc = Get-Command gcc -ErrorAction SilentlyContinue
if ($Gcc -and ($IsMinGwBuild -or $ResolvedArch -eq "x64")) {
    $GccDir = Split-Path $Gcc.Source -Parent
    foreach ($Dll in @("libstdc++-6.dll", "libgcc_s_seh-1.dll", "libwinpthread-1.dll")) {
        $From = Join-Path $GccDir $Dll
        $To = Join-Path $Dest $Dll
        if ((Test-Path $From) -and -not (Test-Path $To)) {
            Copy-Item $From $To
        }
    }
}

# For MSVC builds, bundle app-local VC++ CRT redistributable DLLs so the portable
# archive, Inno Setup installer, and MSIX package run without a separate vcredist install.
$VcRedistExes = Get-ChildItem -Path $Dest -Filter "vc_redist*.exe" -ErrorAction SilentlyContinue
if ($VcRedistExes -or (-not $IsMinGwBuild -and -not $Gcc)) {
    $CrtDirs = @()
    if ($env:VCToolsRedistDir -and (Test-Path $env:VCToolsRedistDir)) {
        $CrtDirs += Get-ChildItem -Path (Join-Path $env:VCToolsRedistDir $ResolvedArch) -Directory -Filter "Microsoft.VC*.CRT" -ErrorAction SilentlyContinue
    }
    if (-not $CrtDirs) {
        $VsWhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
        if (Test-Path $VsWhere) {
            $VsPath = (& $VsWhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.ARM64 -property installationPath 2>$null | Select-Object -First 1)
            if (-not $VsPath) {
                $VsPath = (& $VsWhere -latest -products * -property installationPath 2>$null | Select-Object -First 1)
            }
            if ($VsPath) {
                $RedistRoot = Join-Path $VsPath "VC\Redist\MSVC"
                if (Test-Path $RedistRoot) {
                    $CrtDirs += Get-ChildItem -Path $RedistRoot -Directory -ErrorAction SilentlyContinue |
                        Sort-Object Name -Descending |
                        ForEach-Object { Get-ChildItem -Path (Join-Path $_.FullName $ResolvedArch) -Directory -Filter "Microsoft.VC*.CRT" -ErrorAction SilentlyContinue }
                }
            }
        }
    }
    $SelectedCrtDir = $CrtDirs | Select-Object -First 1
    if ($SelectedCrtDir) {
        Write-Host "Copying MSVC CRT runtime DLLs ($ResolvedArch) from $($SelectedCrtDir.FullName)..."
        foreach ($Dll in @("vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll", "msvcp140_1.dll", "msvcp140_2.dll", "concrt140.dll")) {
            $From = Join-Path $SelectedCrtDir.FullName $Dll
            if (Test-Path $From) {
                Copy-Item -Force $From (Join-Path $Dest $Dll)
            }
        }
    }
    if ($VcRedistExes) {
        $VcRedistExes | Remove-Item -Force -ErrorAction SilentlyContinue
    }
}

# Bundle QEMU co-simulation binary and dependencies into data/bin for out-of-the-box ESP32/STM32 simulation
$QemuOut = Join-Path $Root "resources\qemu-cosim\build\out"
$QemuExe = Join-Path $QemuOut "qemu-system-xtensa.exe"
if (Test-Path $QemuExe) {
    Write-Host "Copying QEMU co-simulation binary and dependencies to bundle..."
    $DestBin = Join-Path $Dest "data\bin"
    if (-not (Test-Path $DestBin)) {
        New-Item -ItemType Directory -Force -Path $DestBin | Out-Null
    }
    Copy-Item -Force $QemuExe $DestBin
    Get-ChildItem -Path $QemuOut -Filter "*.dll" | Copy-Item -Destination $DestBin -Force
    foreach ($RomDir in @(
        (Join-Path $QemuOut "qemu-bundle\qemu\share"),
        (Join-Path $Root "resources\qemu-cosim\build\src\pc-bios")
    )) {
        if (Test-Path (Join-Path $RomDir "esp32-v3-rom.bin")) {
            Get-ChildItem -Path $RomDir -Filter "esp32-v3-rom*.bin" | Copy-Item -Destination $DestBin -Force
            break
        }
    }
}

@"
Circuit Simulator
Run circuitsimulator.exe in this folder.
Qt libraries were copied by windeployqt and must stay next to the exe.
"@ | Set-Content -Encoding utf8 (Join-Path $Dest "README.txt")

Write-Host "Bundle written to $Dest"

function Find-WindowsSdkTool {
    param([Parameter(Mandatory)][string]$ToolName)
    $cmd = Get-Command $ToolName -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $kits = "${env:ProgramFiles(x86)}\Windows Kits\10\bin"
    if (Test-Path $kits) {
        $archOrder = if ($ResolvedArch -eq "arm64") { @("arm64", "x64") } else { @("x64", "arm64") }
        foreach ($sdkArch in $archOrder) {
            $found = Get-ChildItem -Path $kits -Recurse -Filter $ToolName -ErrorAction SilentlyContinue |
                Where-Object { $_.FullName -like "*\$sdkArch\*" } |
                Sort-Object FullName -Descending |
                Select-Object -First 1
            if ($found) { return $found.FullName }
        }
    }
    return $null
}

function Find-SignTool {
    return Find-WindowsSdkTool -ToolName "signtool.exe"
}

function Invoke-SignBinary {
    param([string]$FilePath)
    if (-not ($CertPath -or $CertThumbprint)) { return }
    $st = Find-SignTool
    if (-not $st) {
        throw "signtool.exe was not found. Install the Windows SDK or ensure signtool.exe is on PATH."
    }
    Write-Host "Signing $FilePath..."
    $signArgs = @("sign", "/fd", "SHA256")
    if ($CertPath) {
        $signArgs += @("/f", $CertPath)
        if ($CertPassword) {
            $signArgs += @("/p", $CertPassword)
        }
    } elseif ($CertThumbprint) {
        $signArgs += @("/sha1", $CertThumbprint)
    }
    $tsArgs = $signArgs + @("/tr", "http://timestamp.digicert.com", "/td", "SHA256", $FilePath)
    & $st $tsArgs
    if ($LASTEXITCODE -ne 0) {
        Write-Warning "Timestamped signing failed; retrying without timestamp..."
        $noTsArgs = $signArgs + @($FilePath)
        & $st $noTsArgs
        if ($LASTEXITCODE -ne 0) {
            throw "Signing failed for $FilePath with exit code $LASTEXITCODE"
        }
    }
    Write-Host "Successfully signed: $FilePath"
}

function ConvertTo-MsixVersion {
    param([Parameter(Mandatory)][string]$RawVersion)
    $clean = $RawVersion.Trim() -replace '^[vV]', ''
    $core = ($clean -split '[-+]', 2)[0]
    $parts = @($core -split '\.' | Where-Object { $_ -ne '' })
    if ($parts.Count -lt 1 -or $parts.Count -gt 4) {
        throw "Cannot convert version '$RawVersion' to a 4-part MSIX version."
    }
    $nums = @()
    foreach ($p in $parts) {
        $n = 0
        if (-not [int]::TryParse($p, [ref]$n) -or $n -lt 0 -or $n -gt 65535) {
            throw "Invalid MSIX version component '$p' in '$RawVersion' (must be 0..65535)."
        }
        $nums += $n
    }
    while ($nums.Count -lt 3) {
        $nums += 0
    }
    # Microsoft Store reserves the 4th segment (revision) and requires it to be 0.
    if ($nums.Count -eq 3) {
        $nums += 0
    } elseif ($MsixStore -and $nums[3] -ne 0) {
        throw "Microsoft Store MSIX packages require the 4th version segment to be 0 (got '$($nums -join '.')')."
    }
    return ($nums -join '.')
}

function Get-DefaultMsixPublisher {
    if ($CertPath -and (Test-Path $CertPath)) {
        try {
            $flags = [System.Security.Cryptography.X509Certificates.X509KeyStorageFlags]::DefaultKeySet
            $cert = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2($CertPath, $CertPassword, $flags)
            $subj = $cert.Subject
            $cert.Dispose()
            if ($subj) { return $subj }
        } catch {
            Write-Warning "Could not inspect Subject from ${CertPath}: $_"
        }
    } elseif ($CertThumbprint) {
        $storeCert = Get-ChildItem Cert:\CurrentUser\My, Cert:\LocalMachine\My -ErrorAction SilentlyContinue |
            Where-Object { $_.Thumbprint -eq $CertThumbprint } |
            Select-Object -First 1
        if ($storeCert -and $storeCert.Subject) {
            return $storeCert.Subject
        }
    }
    $pubCer = Join-Path $Root "resources\CircuitSimulator-Public.cer"
    if (Test-Path $pubCer) {
        try {
            $cert = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2($pubCer)
            $subj = $cert.Subject
            $cert.Dispose()
            if ($subj) { return $subj }
        } catch {
            Write-Warning "Could not inspect Subject from ${pubCer}: $_"
        }
    }
    return "CN=Circuit Simulator, O=Veli Tasali"
}

function New-MsixVisualAssets {
    param(
        [Parameter(Mandatory)][string]$IconsDir,
        [Parameter(Mandatory)][string]$AssetsDir
    )
    Add-Type -AssemblyName System.Drawing
    New-Item -ItemType Directory -Force -Path $AssetsDir | Out-Null

    $sourcePng = Join-Path $IconsDir "circuitsimulator.png"
    if (-not (Test-Path $sourcePng)) {
        throw "Missing app icon at $sourcePng"
    }

    function Write-IconPng {
        param(
            [int]$Width,
            [int]$Height,
            [double]$IconScale,
            [string]$OutPath
        )
        # Use pre-rendered exact pixel-size icons when available and unpadded.
        if ($Width -eq $Height -and [math]::Abs($IconScale - 1.0) -lt 0.001) {
            $exact = Join-Path $IconsDir "circuitsimulator_${Width}.png"
            if (Test-Path $exact) {
                Copy-Item -Force $exact $OutPath
                return
            }
        }
        $src = [System.Drawing.Image]::FromFile($sourcePng)
        $bmp = New-Object System.Drawing.Bitmap($Width, $Height, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
        $gfx = [System.Drawing.Graphics]::FromImage($bmp)
        try {
            $gfx.Clear([System.Drawing.Color]::Transparent)
            $gfx.CompositingMode = [System.Drawing.Drawing2D.CompositingMode]::SourceCopy
            $gfx.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
            $gfx.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
            $gfx.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
            $gfx.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality

            $side = [int][math]::Round([math]::Min($Width, $Height) * $IconScale)
            $x = [int][math]::Floor(($Width - $side) / 2.0)
            $y = [int][math]::Floor(($Height - $side) / 2.0)

            $attrs = New-Object System.Drawing.Imaging.ImageAttributes
            $attrs.SetWrapMode([System.Drawing.Drawing2D.WrapMode]::TileFlipXY)
            $destRect = New-Object System.Drawing.Rectangle($x, $y, $side, $side)
            $gfx.DrawImage($src, $destRect, 0, 0, $src.Width, $src.Height, [System.Drawing.GraphicsUnit]::Pixel, $attrs)
            $attrs.Dispose()

            $bmp.Save($OutPath, [System.Drawing.Imaging.ImageFormat]::Png)
        } finally {
            $gfx.Dispose()
            $bmp.Dispose()
            $src.Dispose()
        }
    }

    # Store logo
    Write-IconPng -Width 50  -Height 50  -IconScale 1.0  -OutPath (Join-Path $AssetsDir "StoreLogo.scale-100.png")
    Write-IconPng -Width 100 -Height 100 -IconScale 1.0  -OutPath (Join-Path $AssetsDir "StoreLogo.scale-200.png")
    Write-IconPng -Width 200 -Height 200 -IconScale 1.0  -OutPath (Join-Path $AssetsDir "StoreLogo.scale-400.png")

    # App list / taskbar / file association icons
    Write-IconPng -Width 44  -Height 44  -IconScale 0.92 -OutPath (Join-Path $AssetsDir "Square44x44Logo.scale-100.png")
    Write-IconPng -Width 88  -Height 88  -IconScale 0.92 -OutPath (Join-Path $AssetsDir "Square44x44Logo.scale-200.png")
    foreach ($sz in @(16, 24, 32, 48, 256)) {
        Write-IconPng -Width $sz -Height $sz -IconScale 1.0 -OutPath (Join-Path $AssetsDir "Square44x44Logo.targetsize-$sz.png")
        Write-IconPng -Width $sz -Height $sz -IconScale 1.0 -OutPath (Join-Path $AssetsDir "Square44x44Logo.targetsize-${sz}_altform-unplated.png")
        Write-IconPng -Width $sz -Height $sz -IconScale 1.0 -OutPath (Join-Path $AssetsDir "Square44x44Logo.targetsize-${sz}_altform-lightunplated.png")
    }

    # Start tiles (centered with safe padding per Windows Store visual guidelines)
    Write-IconPng -Width 71  -Height 71  -IconScale 0.68 -OutPath (Join-Path $AssetsDir "SmallTile.scale-100.png")
    Write-IconPng -Width 142 -Height 142 -IconScale 0.68 -OutPath (Join-Path $AssetsDir "SmallTile.scale-200.png")
    Write-IconPng -Width 150 -Height 150 -IconScale 0.62 -OutPath (Join-Path $AssetsDir "Square150x150Logo.scale-100.png")
    Write-IconPng -Width 300 -Height 300 -IconScale 0.62 -OutPath (Join-Path $AssetsDir "Square150x150Logo.scale-200.png")
    Write-IconPng -Width 310 -Height 150 -IconScale 0.62 -OutPath (Join-Path $AssetsDir "Wide310x150Logo.scale-100.png")
    Write-IconPng -Width 620 -Height 300 -IconScale 0.62 -OutPath (Join-Path $AssetsDir "Wide310x150Logo.scale-200.png")
}

function Build-MsixPackage {
    $makeAppx = Find-WindowsSdkTool -ToolName "makeappx.exe"
    $makePri = Find-WindowsSdkTool -ToolName "makepri.exe"
    if (-not $makeAppx -or -not $makePri) {
        throw "Windows SDK packaging tools (makeappx.exe, makepri.exe) were not found. Install the Windows 10/11 SDK."
    }

    $manifestTemplate = Join-Path $PSScriptRoot "AppxManifest.xml.in"
    if (-not (Test-Path $manifestTemplate)) {
        throw "Missing MSIX manifest template at $manifestTemplate"
    }

    $pkgName = if ($MsixPackageName) { $MsixPackageName } elseif ($env:MSIX_PACKAGE_NAME) { $env:MSIX_PACKAGE_NAME } else { "VeliTasal.CircuitSimulator" }
    $pubDisplay = if ($MsixPublisherDisplayName) { $MsixPublisherDisplayName } elseif ($env:MSIX_PUBLISHER_DISPLAY_NAME) { $env:MSIX_PUBLISHER_DISPLAY_NAME } else { "Veli Tasalı" }
    $displayName = if ($MsixDisplayName) { $MsixDisplayName } elseif ($env:MSIX_DISPLAY_NAME) { $env:MSIX_DISPLAY_NAME } elseif ($MsixStore) { "CircuitSimulator" } else { "Circuit Simulator" }
    $publisher = if ($MsixPublisher) { $MsixPublisher } elseif ($env:MSIX_PUBLISHER) { $env:MSIX_PUBLISHER } elseif ($MsixStore) { "CN=9B236237-082F-4DD3-A002-F2A1986EB871" } else { Get-DefaultMsixPublisher }
    $msixVer = ConvertTo-MsixVersion -RawVersion $(if ($MsixVersion) { $MsixVersion } else { $Version })

    $staging = Join-Path $Root "dist\msix-staging"
    if (Test-Path $staging) {
        Remove-Item -Recurse -Force $staging
    }
    New-Item -ItemType Directory -Path $staging | Out-Null

    Write-Host "Staging MSIX layout in $staging..."
    Copy-Item -Path (Join-Path $Dest "*") -Destination $staging -Recurse -Force
    Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $staging "README.txt")

    # For Microsoft Store submissions, ensure the inner executable is clean/unsigned
    # so Partner Center re-signing does not encounter an untrusted self-signed signature.
    if ($MsixStore) {
        Copy-Item -Force $Built (Join-Path $staging $ExeName)
    }

    $assetsDir = Join-Path $staging "Assets"
    $iconsDir = Join-Path $Root "resources\icons"
    Write-Host "Generating MSIX visual assets..."
    New-MsixVisualAssets -IconsDir $iconsDir -AssetsDir $assetsDir

    $manifestXml = Get-Content -Raw -Encoding utf8 $manifestTemplate
    $manifestXml = $manifestXml.Replace("@PACKAGE_NAME@", [System.Security.SecurityElement]::Escape($pkgName))
    $manifestXml = $manifestXml.Replace("@PUBLISHER@", [System.Security.SecurityElement]::Escape($publisher))
    $manifestXml = $manifestXml.Replace("@PUBLISHER_DISPLAY_NAME@", [System.Security.SecurityElement]::Escape($pubDisplay))
    $manifestXml = $manifestXml.Replace("@DISPLAY_NAME@", [System.Security.SecurityElement]::Escape($displayName))
    $manifestXml = $manifestXml.Replace("@MSIX_VERSION@", [System.Security.SecurityElement]::Escape($msixVer))
    $manifestXml = $manifestXml.Replace("@PROCESSOR_ARCH@", [System.Security.SecurityElement]::Escape($ResolvedArch))

    $manifestOut = Join-Path $staging "AppxManifest.xml"
    [System.IO.File]::WriteAllText($manifestOut, $manifestXml, (New-Object System.Text.UTF8Encoding($false)))

    $priRoot = Join-Path $Root "dist\pri-staging"
    $priConfig = Join-Path $Root "dist\priconfig.xml"
    $priTempOut = Join-Path $Root "dist\resources.pri"
    $priDump = Join-Path $Root "dist\resources.pri.xml"
    $priDest = Join-Path $staging "resources.pri"
    try {
        Write-Host "Generating resources.pri with makepri.exe..."
        # Stage only Assets\ under an isolated project root and index from "\" so
        # makepri preserves the "Assets" ResourceMapSubtree (Files/Assets/*.png),
        # matching AppxManifest.xml paths without indexing Qt/MinGW/QML files.
        if (Test-Path $priRoot) {
            Remove-Item -Recurse -Force $priRoot
        }
        New-Item -ItemType Directory -Path $priRoot | Out-Null
        Copy-Item -Recurse -Force $assetsDir (Join-Path $priRoot "Assets")

        $priConfigXml = @"
<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<resources targetOsVersion="10.0.0" majorVersion="1">
  <index root="\" startIndexAt="\">
    <default>
      <qualifier name="Language" value="en-US"/>
      <qualifier name="Contrast" value="standard"/>
      <qualifier name="Scale" value="100"/>
      <qualifier name="HomeRegion" value="001"/>
      <qualifier name="TargetSize" value="256"/>
      <qualifier name="LayoutDirection" value="LTR"/>
      <qualifier name="Theme" value="dark"/>
      <qualifier name="AlternateForm" value=""/>
      <qualifier name="DXFeatureLevel" value="DX9"/>
      <qualifier name="Configuration" value=""/>
      <qualifier name="DeviceFamily" value="Universal"/>
      <qualifier name="Custom" value=""/>
    </default>
    <indexer-config type="folder" foldernameAsQualifier="true" filenameAsQualifier="true" qualifierDelimiter="."/>
  </index>
</resources>
"@
        [System.IO.File]::WriteAllText($priConfig, $priConfigXml, (New-Object System.Text.UTF8Encoding($false)))
        Remove-Item -Force -ErrorAction SilentlyContinue $priTempOut, $priDump
        & $makePri new /pr $priRoot /cf $priConfig /mn $manifestOut /of $priTempOut /o | Out-Host
        if ($LASTEXITCODE -ne 0) {
            throw "makepri new failed with exit code $LASTEXITCODE"
        }

        # Verify all AppxManifest.xml asset references resolve under Files/Assets/.
        & $makePri dump /if $priTempOut /of $priDump /o | Out-Null
        if ($LASTEXITCODE -ne 0) {
            throw "makepri dump verification failed with exit code $LASTEXITCODE"
        }
        [xml]$priXml = Get-Content -Raw -Encoding utf8 $priDump
        $indexedUris = @($priXml.SelectNodes("//NamedResource/@uri") | ForEach-Object { $_.Value })
        $requiredAssets = @(
            "StoreLogo.png",
            "Square44x44Logo.png",
            "Square150x150Logo.png",
            "SmallTile.png",
            "Wide310x150Logo.png"
        )
        foreach ($asset in $requiredAssets) {
            $expectedSuffix = "/Files/Assets/$asset"
            if (-not ($indexedUris | Where-Object { $_.EndsWith($expectedSuffix, [System.StringComparison]::OrdinalIgnoreCase) })) {
                throw "resources.pri verification failed: missing expected resource '$expectedSuffix'."
            }
        }

        Move-Item -Force $priTempOut $priDest
    } finally {
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $priRoot
        Remove-Item -Force -ErrorAction SilentlyContinue $priConfig, $priTempOut, $priDump
    }

    $msixName = if ($MsixStore) { "CircuitSimulator-store-$ResolvedArch.msix" } else { "CircuitSimulator-$ResolvedArch.msix" }
    $msixOut = Join-Path $Root "dist\$msixName"
    Write-Host "Packing MSIX ($pkgName v$msixVer, Arch=$ResolvedArch, Publisher=$publisher)..."
    & $makeAppx pack /o /d $staging /p $msixOut | Out-Host
    if ($LASTEXITCODE -ne 0) {
        throw "makeappx pack failed with exit code $LASTEXITCODE"
    }

    if ($MsixStore) {
        Write-Host "Microsoft Store MSIX created (unsigned for Partner Center upload): $msixOut"
    } elseif ($CertPath -or $CertThumbprint) {
        Invoke-SignBinary $msixOut
        Write-Host "Signed MSIX created successfully: $msixOut"
    } else {
        Write-Host "Unsigned MSIX created: $msixOut"
        Write-Host "Note: Sign with -CertPath/-CertThumbprint to sideload, or pass -MsixStore for Partner Center upload."
    }
}

# Sign the main executable before bundling or archiving
if ($CertPath -or $CertThumbprint) {
    Invoke-SignBinary (Join-Path $Dest $ExeName)
}

$IssScript = Join-Path $PSScriptRoot "circuitsimulator.iss"

function Find-Iscc {
    $cmd = Get-Command iscc -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $candidates = @(
        (Join-Path $env:LOCALAPPDATA "Programs\Inno Setup 6\ISCC.exe"),
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
        "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
    )
    foreach ($path in $candidates) {
        if ($path -and (Test-Path $path)) { return $path }
    }
    return $null
}

$Iscc = Find-Iscc

if ($BuildInstaller) {
    if (-not $Iscc) {
        throw "Inno Setup compiler (ISCC.exe) was not found on PATH or standard installation directories. Install Inno Setup 6 (winget install JRSoftware.InnoSetup or choco install innosetup) to compile the installer."
    }
    Write-Host "Compiling Inno Setup installer (version $Version, arch $ResolvedArch)..."
    & $Iscc "/DMyAppVersion=$Version" "/DMyAppArch=$ResolvedArch" $IssScript
    if ($LASTEXITCODE -ne 0) {
        throw "Inno Setup compilation failed with exit code $LASTEXITCODE"
    }
    $InstallerExe = Join-Path $Root "dist\CircuitSimulator-setup-$ResolvedArch.exe"
    if ($CertPath -or $CertThumbprint) {
        Invoke-SignBinary $InstallerExe
    }
    Write-Host "Installer created successfully: $InstallerExe"
} elseif (-not $BuildMsix) {
    if ($Iscc) {
        Write-Host "Inno Setup compiler found at: $Iscc"
        Write-Host "To compile the installer, re-run with -BuildInstaller or execute: & `"$Iscc`" `"/DMyAppVersion=$Version`" `"/DMyAppArch=$ResolvedArch`" `"$IssScript`""
    } else {
        Write-Host "To create an installer executable, install Inno Setup 6 and run: iscc `"/DMyAppVersion=$Version`" `"/DMyAppArch=$ResolvedArch`" `"$IssScript`""
    }
}

if ($BuildMsix) {
    Build-MsixPackage
}
