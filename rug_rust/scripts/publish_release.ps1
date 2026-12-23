<#
.SYNOPSIS
  Builds, optionally Authenticode-signs (Windows Code Signing), Ed25519-signs (`rug_signer`),
  optionally publishes to GitHub Releases and/or Supabase Storage (`rug-releases`),
  and registers the release in `public.rug_app_releases` for Under The Rug (Rust).
#>
param(
    [Parameter(Mandatory = $true)]
    [string]$Version,

    [Parameter(Mandatory = $true)]
    [string]$NotesAr,

    [string]$PrivateKeyFile = "$env:APPDATA\UnderTheRug\release_signing_key.b64",
    [string]$Channel = "stable",
    [int]$RolloutPercent = 100,
    [switch]$Mandatory,

    # Download URLs (if -GitHubRepo is set and -DownloadUrl is empty, uses GitHub Release asset URL)
    [string]$DownloadUrl = "",
    [string]$MirrorUrl = "",
    [string]$AssetName = "",

    # GitHub Releases options (public downloads repo, separate from private source repo)
    [string]$GitHubRepo = "moalasal2005-oss/under-the-rug-releases",
    [switch]$PublishGitHubRelease,
    [switch]$DraftRelease,

    # Windows Authenticode Code Signing options
    [string]$CertThumbprint = $env:CODESIGN_THUMBPRINT,
    [string]$CertSubject = $env:CODESIGN_SUBJECT,
    [string]$CertPfxPath = $env:CODESIGN_PFX_PATH,
    [string]$CertPfxPassword = $env:CODESIGN_PFX_PASSWORD,
    [string]$TimestampUrl = "http://time.certum.pl",
    [string]$SignToolPath = "",
    [switch]$RequireAuthenticode,

    # Supabase options
    [string]$SupabaseUrl = "https://wrepuvrhpxpngjzzegyu.supabase.co",
    [string]$ServiceRoleKey = $env:SUPABASE_SERVICE_ROLE_KEY,
    [switch]$UploadSupabaseMirror
)

$ErrorActionPreference = "Stop"
$ProjectRoot = Split-Path -Parent $PSScriptRoot
Set-Location $ProjectRoot

function Resolve-SignTool {
    param([string]$ExplicitPath)
    if (-not [string]::IsNullOrWhiteSpace($ExplicitPath)) {
        if (-not (Test-Path $ExplicitPath)) {
            throw "signtool.exe not found at '$ExplicitPath'"
        }
        return $ExplicitPath
    }
    $cmd = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }

    $kitsBin = "C:\Program Files (x86)\Windows Kits\10\bin"
    if (Test-Path $kitsBin) {
        $found = Get-ChildItem $kitsBin -Filter "signtool.exe" -Recurse -ErrorAction SilentlyContinue |
            Where-Object { $_.FullName -match "\\x64\\signtool\.exe$" } |
            Sort-Object FullName -Descending |
            Select-Object -First 1
        if ($found) { return $found.FullName }
    }
    return $null
}

function Resolve-GhCli {
    $cmd = Get-Command gh -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $fallback = "C:\Program Files\GitHub CLI\gh.exe"
    if (Test-Path $fallback) { return $fallback }
    return $null
}

if (-not (Test-Path $PrivateKeyFile)) {
    throw "Private signing key not found at $PrivateKeyFile. Run: cargo run --release --bin rug_signer -- keygen `"$PrivateKeyFile`""
}

$CleanVersion = $Version.TrimStart('v', 'V')

# Verify Cargo.toml version matches requested version
$cargoToml = Get-Content "$ProjectRoot\Cargo.toml" -Raw
if ($cargoToml -notmatch "(?m)^version\s*=\s*`"$([regex]::Escape($CleanVersion))`"") {
    throw "Cargo.toml version does not match '$CleanVersion'. Update [package].version in Cargo.toml first!"
}

Write-Host "1/6 Running release tests..." -ForegroundColor Cyan
cargo test --release -- --test-threads=1
if ($LASTEXITCODE -ne 0) { throw "Tests failed!" }

Write-Host "2/6 Building release binary & signer..." -ForegroundColor Cyan
cargo build --release
if ($LASTEXITCODE -ne 0) { throw "Build failed!" }

if ([string]::IsNullOrWhiteSpace($AssetName)) {
    $AssetName = "under_the_rug_v$CleanVersion.exe"
}

$ExePath = "$ProjectRoot\target\release\under_the_rug_rs.exe"
$ReleaseCopyPath = "$ProjectRoot\target\release\$AssetName"
$ZipName = [System.IO.Path]::ChangeExtension($AssetName, ".zip")
$ZipPath = "$ProjectRoot\target\release\$ZipName"
$ShaFilePath = "$ReleaseCopyPath.sha256"
Copy-Item $ExePath $ReleaseCopyPath -Force

# 3/6 Windows Authenticode signing MUST happen BEFORE rug_signer.exe (signing alters PE size & SHA-256)
$HasThumbprint = -not [string]::IsNullOrWhiteSpace($CertThumbprint)
$HasSubject = -not [string]::IsNullOrWhiteSpace($CertSubject)
$HasPfx = -not [string]::IsNullOrWhiteSpace($CertPfxPath)
$ShouldAuthenticodeSign = $HasThumbprint -or $HasSubject -or $HasPfx

if ($RequireAuthenticode -and -not $ShouldAuthenticodeSign) {
    throw "RequireAuthenticode is set, but no certificate was provided (-CertThumbprint, -CertSubject, or -CertPfxPath)."
}

if ($ShouldAuthenticodeSign) {
    Write-Host "3/6 Signing binary with Windows Authenticode..." -ForegroundColor Cyan
    $SignTool = Resolve-SignTool -ExplicitPath $SignToolPath
    if (-not $SignTool) {
        throw "signtool.exe not found. Install Windows 10/11 SDK or pass -SignToolPath."
    }

    $SignArgs = @("sign", "/fd", "sha256", "/tr", $TimestampUrl, "/td", "sha256", "/d", "Under The Rug")
    if ($HasPfx) {
        if (-not (Test-Path $CertPfxPath)) {
            throw "PFX certificate not found at '$CertPfxPath'"
        }
        $SignArgs += @("/f", $CertPfxPath)
        if (-not [string]::IsNullOrWhiteSpace($CertPfxPassword)) {
            $SignArgs += @("/p", $CertPfxPassword)
        }
    } elseif ($HasThumbprint) {
        $CleanThumb = ($CertThumbprint -replace "\s+", "").ToUpperInvariant()
        $SignArgs += @("/sha1", $CleanThumb)
    } elseif ($HasSubject) {
        $SignArgs += @("/n", $CertSubject)
    }
    $SignArgs += $ReleaseCopyPath

    & $SignTool @SignArgs
    if ($LASTEXITCODE -ne 0) { throw "Authenticode signing failed!" }

    & $SignTool verify /pa /v $ReleaseCopyPath | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "Authenticode signature verification failed!" }
    Write-Host "    Authenticode signature verified via $SignTool" -ForegroundColor Green
} else {
    Write-Host "3/6 Skipping Windows Authenticode signing (pass -CertThumbprint, -CertSubject, or -CertPfxPath to sign)." -ForegroundColor Yellow
}

$StageDir = Join-Path ([System.IO.Path]::GetTempPath()) ("rug_zip_" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $StageDir | Out-Null
try {
    Copy-Item $ReleaseCopyPath (Join-Path $StageDir "Under the Rug.exe") -Force
    if (Test-Path $ZipPath) { Remove-Item $ZipPath -Force }
    Compress-Archive -Path (Join-Path $StageDir "Under the Rug.exe") -DestinationPath $ZipPath -CompressionLevel Optimal
} finally {
    if (Test-Path $StageDir) { Remove-Item $StageDir -Recurse -Force }
}
$ZipHash = (Get-FileHash -Path $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()

Write-Host "4/6 Generating SHA-256 & Ed25519 manifest signature..." -ForegroundColor Cyan
$SignerOutput = & "$ProjectRoot\target\release\rug_signer.exe" sign $PrivateKeyFile $CleanVersion $ReleaseCopyPath
if ($LASTEXITCODE -ne 0) { throw "Ed25519 signing failed!" }

$meta = @{}
foreach ($line in $SignerOutput) {
    if ($line -match "^([^=]+)=(.+)$") {
        $meta[$matches[1]] = $matches[2]
    }
}
@(
    "$($meta['SHA256'])  $AssetName"
    "$ZipHash  $ZipName"
) | Set-Content -Path $ShaFilePath -Encoding Ascii

$parts = $CleanVersion.Split('.')
$VersionCode = ([int64]$parts[0] * 10000) + ([int64]$parts[1] * 100) + ([int64]$parts[2])
$ObjectName = "windows-x64/$AssetName"
$HasGitHubRepo = -not [string]::IsNullOrWhiteSpace($GitHubRepo)

if ([string]::IsNullOrWhiteSpace($DownloadUrl)) {
    if ($HasGitHubRepo) {
        $DownloadUrl = "https://github.com/$GitHubRepo/releases/download/v$CleanVersion/$AssetName"
    } else {
        $DownloadUrl = "$($SupabaseUrl.TrimEnd('/'))/storage/v1/object/public/rug-releases/$ObjectName"
    }
}

$UseSupabasePrimary = $DownloadUrl.StartsWith("$($SupabaseUrl.TrimEnd('/'))/storage/")

if ($PublishGitHubRelease) {
    if (-not $HasGitHubRepo) {
        throw "Set -GitHubRepo 'owner/repo' (or `$env:GITHUB_REPOSITORY) to publish a GitHub Release."
    }
    $GhExe = Resolve-GhCli
    if (-not $GhExe) {
        throw "GitHub CLI ('gh') is not installed. Install via: winget install GitHub.cli"
    }
    Write-Host "5/6 Uploading release asset to GitHub Releases ($GitHubRepo tag v$CleanVersion)..." -ForegroundColor Cyan
    $Tag = "v$CleanVersion"
    $ExistingRelease = $false
    & $GhExe release view $Tag --repo $GitHubRepo *> $null
    if ($LASTEXITCODE -eq 0) { $ExistingRelease = $true }

    if ($ExistingRelease) {
        & $GhExe release upload $Tag $ZipPath $ReleaseCopyPath $ShaFilePath --repo $GitHubRepo --clobber
        if ($LASTEXITCODE -ne 0) { throw "Failed to upload assets to existing GitHub Release $Tag" }
    } else {
        $GhArgs = @("release", "create", $Tag, $ZipPath, $ReleaseCopyPath, $ShaFilePath, "--repo", $GitHubRepo, "--title", "Under The Rug v$CleanVersion", "--notes", $NotesAr)
        if ($DraftRelease) { $GhArgs += "--draft" }
        & $GhExe @GhArgs
        if ($LASTEXITCODE -ne 0) { throw "Failed to create GitHub Release $Tag" }
    }
} else {
    Write-Host "5/6 Skipping GitHub Release upload (pass -PublishGitHubRelease -GitHubRepo 'owner/repo' to upload)." -ForegroundColor Yellow
}

if (-not [string]::IsNullOrWhiteSpace($ServiceRoleKey)) {
    if ($UseSupabasePrimary -or $UploadSupabaseMirror) {
        Write-Host "    Uploading binary to Supabase Storage (rug-releases/$ObjectName)..." -ForegroundColor Cyan
        $UploadUrl = "$($SupabaseUrl.TrimEnd('/'))/storage/v1/object/rug-releases/$ObjectName"
        $Headers = @{
            "Authorization" = "Bearer $ServiceRoleKey"
            "apikey"        = $ServiceRoleKey
            "x-upsert"      = "true"
            "Content-Type"  = "application/octet-stream"
        }
        Invoke-RestMethod -Method Post -Uri $UploadUrl -Headers $Headers -InFile $ReleaseCopyPath | Out-Null

        if ($UploadSupabaseMirror -and [string]::IsNullOrWhiteSpace($MirrorUrl)) {
            $MirrorUrl = "$($SupabaseUrl.TrimEnd('/'))/storage/v1/object/public/rug-releases/$ObjectName"
        }
    }

    Write-Host "6/6 Publishing release row to public.rug_app_releases..." -ForegroundColor Cyan
    $RestUrl = "$($SupabaseUrl.TrimEnd('/'))/rest/v1/rug_app_releases?on_conflict=version,channel,platform"
    $Body = @{
        version               = $CleanVersion
        version_code          = $VersionCode
        channel               = $Channel
        platform              = "windows-x64"
        download_url          = $DownloadUrl
        mirror_url            = $(if ([string]::IsNullOrWhiteSpace($MirrorUrl)) { $null } else { $MirrorUrl })
        file_size             = [int64]$meta["FILE_SIZE"]
        sha256                = $meta["SHA256"]
        ed25519_sig           = $meta["ED25519_SIG"]
        notes_ar              = $NotesAr
        min_supported_version = "1.0.0"
        is_mandatory          = [bool]$Mandatory
        rollout_percent       = $RolloutPercent
        is_active             = $true
    } | ConvertTo-Json -Depth 4
    $RestHeaders = @{
        "Authorization" = "Bearer $ServiceRoleKey"
        "apikey"        = $ServiceRoleKey
        "Content-Type"  = "application/json; charset=utf-8"
        "Prefer"        = "resolution=merge-duplicates"
    }
    Invoke-RestMethod -Method Post -Uri $RestUrl -Headers $RestHeaders -Body ([System.Text.Encoding]::UTF8.GetBytes($Body)) | Out-Null
    Write-Host "Release v$CleanVersion published successfully!" -ForegroundColor Green
} else {
    Write-Host "6/6 Signed artifact ready (set SUPABASE_SERVICE_ROLE_KEY to register in rug_app_releases):" -ForegroundColor Yellow
    Write-Host "  File     : $ReleaseCopyPath"
    Write-Host "  ZIP File : $ZipPath"
    Write-Host "  SHA File : $ShaFilePath"
    Write-Host "  App URL  : $DownloadUrl"
    if ($HasGitHubRepo) {
        Write-Host "  Web ZIP  : https://github.com/$GitHubRepo/releases/download/v$CleanVersion/$ZipName"
    }
    if (-not [string]::IsNullOrWhiteSpace($MirrorUrl)) {
        Write-Host "  Mirror   : $MirrorUrl"
    }
    Write-Host "  Size     : $($meta['FILE_SIZE'])"
    Write-Host "  SHA-256  : $($meta['SHA256'])"
    Write-Host "  Ed25519  : $($meta['ED25519_SIG'])"
    Write-Host "  Code     : $VersionCode"
}
